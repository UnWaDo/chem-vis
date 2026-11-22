const { chromium } = require("playwright");
const assert = require("node:assert/strict");

async function testViewer(url) {
  const browser = await chromium.launch({
    args: [
      "--enable-unsafe-webgpu", "--enable-unsafe-swiftshader", "--use-angle=swiftshader",
      "--use-vulkan=swiftshader", "--enable-features=Vulkan", "--disable-vulkan-surface",
      "--disable-dev-shm-usage", "--disable-gpu-sandbox",
    ],
  });
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("console", msg => {
      if (msg.type() === "error" && /panicked|validation error|uncaptured/i.test(msg.text())) {
        errors.push(msg.text());
      }
    });
    await page.goto(url);
    const canvas = page.locator("canvas[data-ready=true]");
    await canvas.waitFor({timeout: 60000});
    await page.waitForTimeout(1000);
    const demo = await canvas.screenshot();
    await page.locator("#picker").setInputFiles({
      name: "water.xyz", mimeType: "text/plain",
      buffer: Buffer.from("3\nwater\nO 0 0 0\nH .76 .58 0\nH -.76 .58 0\n"),
    });
    await page.waitForTimeout(1500);
    assert.ok(!demo.equals(await canvas.screenshot()), "Opening water.xyz should change the view");
    assert.deepEqual(errors, []);
    console.log("WebGPU rendered the demo and opened water.xyz");
  } finally {
    await browser.close();
  }
}

testViewer(process.argv[2]).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
