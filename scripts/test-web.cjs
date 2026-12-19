const {chromium} = require("playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");

const frame = "3\nwater\nO 0 0 0\nH .76 .58 0\nH -.76 .58 0\n";
const trajectory = frame.repeat(300); // Forces a full read after indexing the head.
const settings = "molviz/settings.toml";

async function waitForDataset(page, name) {
  await page.waitForFunction(name => Object.entries(localStorage).some(([key, text]) =>
    key.startsWith("molviz/projects/") && text.includes('last_dataset = "' + name + '"')), name);
}

async function shellAction(page, action, args) {
  await page.evaluate(async ([action, args]) => {
    const module = performance.getEntriesByType("resource").find(e => e.name.endsWith("/browser.js"));
    await (await import(module.name))[action](...args);
  }, [action, args]);
}

// Optional WebAssembly-in-WebAssembly check for a local build of modules/atom_table.rs.
// The egui controls are rendered on the WebGPU canvas, so use a fixed viewport.
async function testModule(page, canvas, binary) {
  const click = async (x, y) => {
    await page.mouse.click(x, y, {delay: 110});
    await page.waitForTimeout(250);
  };
  await page.setViewportSize({width:1180, height:780});
  await page.mouse.move(712,365);
  await page.waitForTimeout(500);
  await page.keyboard.press("Control+,", {delay:120});
  await page.waitForTimeout(250);
  await click(536,120); // Modules
  const pick = page.waitForEvent("filechooser");
  await click(375,444);
  await (await pick).setFiles(path.resolve(binary));
  await page.waitForTimeout(500);
  await click(342,530); // Install
  await page.waitForFunction(key => localStorage.getItem(key)?.includes("atom-table"), settings);
  await click(470,680); // Apply
  await page.reload();
  await canvas.waitFor({timeout: 90000});
  await page.waitForTimeout(500);
  await page.keyboard.press("Control+s", {delay:120});
  await page.waitForTimeout(250);
  await click(441,190); // Format
  await click(380,430); // Atom table (CSV)
  const downloading = page.waitForEvent("download");
  await click(410,465);
  const download = await downloading;
  assert.equal(download.suggestedFilename(), "benzene.csv");
  const csv = await fs.readFile(await download.path(), "utf8");
  assert.ok(csv.startsWith("atom,element,x_A,y_A,z_A\n1,C,"));
  assert.equal(csv.trimEnd().split("\n").length, 13);
  console.log("Passed local Wasm installation, reload and CSV download");
}

async function testViewer(url) {
  const hess = await fs.readFile(path.join(__dirname, "../crates/io/tests/data/hydrogen.orca.hess"));
  const requests = [];
  const dav = http.createServer((req, res) => {
    if (req.url === "/public.php/webdav/") return res.writeHead(401).end();
    res.setHeader("Access-Control-Allow-Origin", new URL(url).origin);
    res.setHeader("Access-Control-Allow-Methods", "OPTIONS, PROPFIND, GET");
    res.setHeader("Access-Control-Allow-Headers", "Authorization, Range, Depth, Content-Type");
    res.setHeader("Access-Control-Expose-Headers", "Content-Range");
    if (req.method === "OPTIONS") return res.writeHead(204).end();
    requests.push([req.method, req.url, req.headers.range]);
    const share = req.url.startsWith("/storage/public.php/webdav/");
    const credentials = share ? "demo_2-Ab:" : "guest:test";
    if (req.headers.authorization !== "Basic " + Buffer.from(credentials).toString("base64")) {
      return res.writeHead(401).end();
    }
    if (req.method === "PROPFIND") {
      assert.equal(req.headers.depth, "1");
      const item = (href, props) => '<d:response><d:href>' + href + '</d:href><d:propstat><d:prop>' +
        props + '</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>';
      const body = share ?
        item(req.url, "<d:resourcetype><d:collection/></d:resourcetype>") +
        item(req.url + "bad%2Fname", "") + item("/different/file", "") +
        item(req.url + "H2%20%2B1.hess", "<d:getcontentlength>" + hess.length + "</d:getcontentlength>") :
        req.url === "/dav/" ? item("/dav/sub/", "<d:resourcetype><d:collection/></d:resourcetype>") :
        item("/dav/sub/remote.xyz", "<d:getcontentlength>" + trajectory.length + "</d:getcontentlength><d:getetag>v1</d:getetag>");
      return res.writeHead(207, {"Content-Type":"application/xml"}).end('<d:multistatus xmlns:d="DAV:">' + body + '</d:multistatus>');
    }
    if (req.url === "/storage/public.php/webdav/H2%20%2B1.hess") return res.end(hess);
    if (req.url !== "/dav/sub/remote.xyz") return res.writeHead(404).end();
    if (req.headers.range) {
      return res.writeHead(206, {"Content-Range":"bytes 0-8191/" + trajectory.length}).end(trajectory.slice(0, 8192));
    }
    res.end(trajectory);
  });
  await new Promise(resolve => dav.listen(0, "127.0.0.1", resolve));
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "molviz-folder-"));
  let browser;
  try {
    browser = await chromium.launch({
      executablePath: process.env.MOLVIZ_TEST_BROWSER,
      args: process.platform === "win32" ? ["--enable-unsafe-webgpu"] :
        ["--enable-unsafe-webgpu", "--enable-unsafe-swiftshader", "--use-angle=swiftshader",
        "--use-vulkan=swiftshader", "--enable-features=Vulkan", "--disable-vulkan-surface",
        "--disable-dev-shm-usage", "--disable-gpu-sandbox"],
    });
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("console", msg => {
      if (msg.type() === "error" && /panicked|validation error|uncaptured/i.test(msg.text())) errors.push(msg.text());
    });
    await page.goto(url);
    const canvas = page.locator("canvas[data-ready=true]");
    await canvas.waitFor({timeout: 90000});
    if (process.env.MOLVIZ_EXAMPLE_WASM) {
      await testModule(page, canvas, process.env.MOLVIZ_EXAMPLE_WASM);
    }
    const demo = await canvas.screenshot();
    const file = (name, data) => ({name, mimeType:"text/plain", buffer:Buffer.from(data)});
    await page.locator("#picker").setInputFiles(file("water.xyz", frame));
    await page.waitForFunction(key => localStorage.getItem(key)?.includes("/water.xyz"), settings);
    assert.ok(!demo.equals(await canvas.screenshot()), "Opening water should change the view");
    const sdf = "pair\n\n\n  2  0  0  0  0  0            999 V2000\n0 0 0 H\n0 0 0.8 H\nM  END\n$$$$\n";
    const mol2 = "@<TRIPOS>MOLECULE\npair\n2 1\nSMALL\nNO_CHARGES\n@<TRIPOS>ATOM\n5 C1 0 0 0 C.2\n6 C2 4 0 0 C.2\n@<TRIPOS>BOND\n1 5 6 2\n";
    for (const [name, text] of [["pairs.sdf", sdf.repeat(2)], ["pair.mol2", mol2],
        ["varied.xyz", frame + "\n1\nvirtual site\nX 1 1 1"]]) {
      await page.locator("#picker").setInputFiles(file(name, text));
      await page.waitForFunction(([key, name]) => localStorage.getItem(key)?.includes("/" + name), [settings, name]);
    }

    // Preflights to public Nextcloud shares are often rejected before the
    // browser can send an Authorization header. No credentials in the fallback.
    const origin = "http://127.0.0.1:" + dav.address().port;
    await shellAction(page, "openLink", [origin + "/index.php/s/TestShare?dir=/", origin + "/public.php/webdav/", "TestShare", "private"]);
    const help = page.locator("#dav-help");
    await help.waitFor();
    assert.equal(await help.locator("a").getAttribute("href"), origin + "/index.php/s/TestShare/download");
    assert.equal(await help.locator("code").textContent(), new URL(url).origin);
    const choose = page.waitForEvent("filechooser");
    await help.locator("#dav-pick").click();
    await (await choose).setFiles(file("test.hess", hess));
    await page.waitForFunction(key => localStorage.getItem(key)?.includes("/test.hess"), settings);
    await page.locator("#picker").setInputFiles([file("cycle.log",
      "* O   R   C   A *\nCARTESIAN COORDINATES (ANGSTROEM)\n--\nH 0 0 1\nH 0 0 1.740848\n\n"),
      file("cycle.001.hess", hess)]);
    await waitForDataset(page, "cycle.log");
    if (process.env.MOLVIZ_ORCA_ZIP) {
      await page.locator("#picker").setInputFiles(path.resolve(process.env.MOLVIZ_ORCA_ZIP));
      await page.waitForFunction(() => Object.entries(localStorage).some(([key, text]) =>
        key.startsWith("molviz/projects/") && /last_dataset = "[^"]*TS_06_1\.log"/.test(text)));
    }

    // A signed scalar field exercises both surface pipelines on an atom-free grid.
    const cube = "field\nsigned\n0 0 0 0\n-2 1 0 0\n-2 0 1 0\n-2 0 0 1\n-1 -1 -1 -1 1 1 1 1\n";
    await page.locator("#picker").setInputFiles(file("signed.cube", cube));
    await page.waitForFunction(key => localStorage.getItem(key)?.includes("/signed.cube"), settings);

    await page.locator("#picker").setInputFiles([file("xtbopt.xyz", trajectory), file("notes.txt", "notes")]);
    await waitForDataset(page, "xtbopt.xyz");
    await fs.mkdir(path.join(root, "md"));
    await fs.mkdir(path.join(root, ".molviz"));
    await fs.writeFile(path.join(root, ".molviz", "project.toml"), 'version = 1\nstyle = "Sticks"\n');
    await fs.writeFile(path.join(root, "md", "run.lammpstrj"),
      "ITEM: TIMESTEP\n0\nITEM: NUMBER OF ATOMS\n2\nITEM: BOX BOUNDS pp pp pp\n0 10\n0 10\n0 10\n" +
      "ITEM: ATOMS id type x y z\n1 1 0 0 0\n2 2 1.1 0 0\n");
    await fs.writeFile(path.join(root, "md", "system.data"),
      "# data\n\n2 atoms\n2 atom types\n1 bonds\n\n0 10 xlo xhi\n0 10 ylo yhi\n0 10 zlo zhi\n\n" +
      "Masses\n\n1 12.011\n2 15.999\n\nAtoms # atomic\n\n1 1 0 0 0\n2 2 1.1 0 0\n\nBonds\n\n1 1 1 2\n");
    await fs.writeFile(path.join(root, "md", "log.lammps"), "LAMMPS (2 Aug 2023)\nunits real\n   Step Temp\n 0 300\n 10 310\nLoop time of 1\n");
    await page.locator("#folder").setInputFiles(root);
    await waitForDataset(page, "md/run.lammpstrj");
    assert.ok(await page.evaluate(() => Object.values(localStorage).some(text =>
      text.includes('last_dataset = "md/run.lammpstrj"') && text.includes('style = "Sticks"'))));

    await shellAction(page, "openLink", [origin + "/storage/index.php/s/demo_2-Ab",
      origin + "/storage/public.php/webdav/", "demo_2-Ab", ""]);
    await waitForDataset(page, "H2 +1.hess");
    assert.ok(!requests.some(([,url]) => url.includes("different") || url.includes("bad")));
    assert.ok(!(await page.evaluate(key => localStorage.getItem(key), settings)).includes("private"));
    const link = origin + "/dav/";
    await shellAction(page, "openLink", [link, link, "guest", "test"]);
    await waitForDataset(page, "sub/remote.xyz");
    assert.ok(requests.some(([method,,range]) => method === "GET" && range === "bytes=0-8191"));
    assert.ok(requests.some(([method,,range]) => method === "GET" && !range));

    const remoteKey = await page.evaluate(key =>
      localStorage.getItem(key).match(/"(browser:\/\/dav\/[^"]+)"/)[1], settings);
    await page.waitForFunction(() => Boolean(navigator.serviceWorker.controller));
    await page.context().setOffline(true);
    await page.reload();
    await canvas.waitFor({timeout: 90000});
    // A successful parse writes the last dataset again from the cached bytes.
    await page.evaluate(() => {
      for (const key of Object.keys(localStorage)) {
        if (localStorage.getItem(key).includes('last_dataset = "sub/remote.xyz"')) localStorage.removeItem(key);
      }
    });
    await shellAction(page, "openRecent", [remoteKey]);
    await waitForDataset(page, "sub/remote.xyz");
    assert.deepEqual(errors, []);
    console.log("Passed WebGPU rendering, single file, multiple files, ORCA Hessians, nested folder, WebDAV with and without CORS and offline reload/reopen");
  } finally {
    await browser?.close();
    dav.close();
    await fs.rm(root, {recursive:true, force:true});
  }
}

testViewer(process.argv[2]).catch(error => { console.error(error); process.exitCode = 1; });
