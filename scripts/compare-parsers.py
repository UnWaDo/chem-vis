"""Compare the Rust reader with independent chemistry/trajectory readers on local examples.

Build with cargo build -p molviz-io --example compare, then run this script with
the executable and one or more example files as arguments. Python dependencies:
cclib, h5py, qc-iodata, qc-gbasis. No project data is sent to any service.
"""
import argparse
from collections import defaultdict
import json
from pathlib import Path
import subprocess

import numpy as np
from numpy.testing import assert_allclose

BOHR = 0.529177210903


def read_rust(executable, path):
    out = subprocess.run([executable, path], capture_output=True, check=True, encoding="utf-8")
    values = defaultdict(list)
    for line in out.stdout.splitlines():
        name, value = line.split("\t", 1)
        values[name].append(value if name == "label" else json.loads(value))
    return values


def compare_log(path, data):
    from cclib.io import ccread
    from cclib.parser.utils import convertor

    ref = ccread(str(path))
    np.testing.assert_array_equal(data["atoms"][0], ref.atomnos)
    # Gaussian can repeat the geometry of a completed optimization in the frequency job.
    # Compare all geometries and all energies in their printed order.
    def distinct_frames(frames):
        # Only collapse immediately repeated, exactly identical printed coordinates.
        return [p for i, p in enumerate(frames) if i == 0 or not np.array_equal(p, frames[i-1])]
    assert_allclose(distinct_frames(data["positions"]), distinct_frames(ref.atomcoords), atol=2e-5)
    assert_allclose(data["energy"], convertor(ref.scfenergies, "eV", "hartree"), atol=3e-6)
    for scheme, charges in getattr(ref, "atomcharges", {}).items():
        key = "charge/" + scheme.lower()
        if key in data:
            assert_allclose(data[key][-1], charges, atol=2e-5)
    if hasattr(ref, "vibfreqs"):
        frequencies = np.array(data["freq"][-1])
        # cclib omits ORCA's printed zero translational and rotational modes.
        if len(frequencies) > len(ref.vibfreqs):
            extra = len(frequencies) - len(ref.vibfreqs)
            assert_allclose(frequencies[:extra], 0, atol=1e-7)
            frequencies = frequencies[extra:]
        assert_allclose(frequencies, ref.vibfreqs, atol=1e-3)
        if hasattr(ref, "vibdisps"):
            assert_allclose(data["mode"][-len(frequencies):], ref.vibdisps, atol=1e-5)
        old_orca_ir = "Mode    freq (cm**-1)   T**2" in path.read_text(errors="replace")
        if old_orca_ir:
            assert not data["ir"], "Transition moments have no printed km/mol column"
        elif hasattr(ref, "vibirs"):
            assert_allclose(data["ir"][-len(frequencies):], ref.vibirs, atol=0.02)
    return f"cclib: {len(ref.atomcoords)} geometries, {len(ref.scfenergies)} SCF energies, {len(getattr(ref, 'vibfreqs', []))} frequencies"


def compare_volume(path, data):
    from iodata import load_one

    ref = load_one(str(path), fmt={"cub": "cube", "cube": "cube"}.get(path.suffix[1:], path.suffix[1:]))
    np.testing.assert_array_equal(data["atoms"][0], ref.atnums)
    assert_allclose(data["positions"][0], ref.atcoords * BOHR, atol=2e-5)
    indices, points, values = zip(*data["sample"])
    points = np.asarray(points)
    if path.suffix.lower() in (".cube", ".cub"):
        cube = ref.cube
        np.testing.assert_array_equal(data["grid"][0], cube.shape)
        assert_allclose(points, (cube.origin + np.asarray(indices) @ cube.axes) * BOHR, atol=3e-6)
        expected = cube.data[tuple(np.asarray(indices).T)]
    else:
        from gbasis.wrappers import from_iodata
        from gbasis.evals.eval import evaluate_basis

        mo = data["field"][0]
        assert data["fields"][0] == ref.mo.norb
        assert_allclose([float(s.split()[2]) for s in data["label"]], ref.mo.energies, atol=5.1e-5)
        assert_allclose([float(s.split()[-1]) for s in data["label"]], ref.mo.occs, atol=0.0051)
        basis = from_iodata(ref)
        expected = ref.mo.coeffs[:, mo] @ evaluate_basis(basis, points / BOHR)
        if path.suffix.lower() == ".fchk":
            from cclib.parser import FChk
            from cclib.parser.utils import convertor

            cc = FChk(str(path)).parse()
            np.testing.assert_array_equal(data["atoms"][0], cc.atomnos)
            assert_allclose(data["positions"], cc.atomcoords, atol=2e-5)
            assert_allclose(ref.mo.energies, convertor(np.concatenate(cc.moenergies), "eV", "hartree"), atol=3e-6)
            assert_allclose(ref.mo.coeffs[:, mo], cc.mocoeffs[0][mo], atol=1e-8)
    assert_allclose(values, expected, atol=8e-6, rtol=8e-5)
    return f"{len(values)} field values, max absolute error {np.max(np.abs(values-expected)):.3g}"


def compare_h5md(path, data):
    import h5py

    with h5py.File(path) as f:
        group = next(g for g in f["particles"].values() if "position" in g)
        pos = group["position/value"]
        factor = 10 if pos.attrs.get("unit") == "nm" else 1
        assert_allclose(data["positions"], pos[:] * factor, atol=1e-5)
        if "box/edges/value" in group:
            box = group["box/edges/value"]
            assert_allclose(data["cell"], box[:] * factor, atol=1e-5)
        if "position/time" in group:
            time = group["position/time"]
            factor = 0.001 if time.attrs.get("unit") == "fs" else 1
            assert_allclose(data["times"][0], time[:] * factor, atol=1e-5)
        return f"h5py: all {pos.shape[0]} frames × {pos.shape[1]} particles ({pos.compression or 'uncompressed'})"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args()
    failed = []
    for path in args.files:
        try:
            data = read_rust(args.executable.resolve(), path)
            compare = compare_h5md if path.suffix == ".h5md" else compare_volume if data["fields"] else compare_log
            print(path.name, compare(path, data), flush=True)
        except (AssertionError, ValueError, KeyError, subprocess.CalledProcessError) as exc:
            failed.append(path)
            print(path.name, getattr(exc, "stderr", "") or repr(exc), flush=True)
    if failed:
        raise SystemExit(1)
