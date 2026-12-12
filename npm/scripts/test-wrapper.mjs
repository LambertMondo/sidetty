#!/usr/bin/env node
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..", "..");

// 1. Verify versions stay aligned across Cargo.toml, pyproject.toml, __init__.py and npm/sidetty/package.json
const cargoToml = fs.readFileSync(path.join(repoRoot, "tui", "Cargo.toml"), "utf8");
const cargoVersion = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
assert.ok(cargoVersion, "Could not parse version from tui/Cargo.toml");

const npmPkg = JSON.parse(
  fs.readFileSync(path.join(repoRoot, "npm", "sidetty", "package.json"), "utf8")
);
assert.equal(npmPkg.version, cargoVersion, "npm/sidetty/package.json version must match tui/Cargo.toml");
assert.equal(npmPkg.optionalDependencies["sidetty-linux-x64"], cargoVersion);
assert.equal(npmPkg.optionalDependencies["sidetty-linux-arm64"], cargoVersion);

const pyProject = fs.readFileSync(path.join(repoRoot, "gtk", "pyproject.toml"), "utf8");
const pyVersion = pyProject.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
assert.equal(pyVersion, cargoVersion, "gtk/pyproject.toml version must match tui/Cargo.toml");

const pyInit = fs.readFileSync(path.join(repoRoot, "gtk", "sidetty", "__init__.py"), "utf8");
const initVersion = pyInit.match(/^__version__\s*=\s*"([^"]+)"/m)?.[1];
assert.equal(initVersion, cargoVersion, "gtk/sidetty/__init__.py __version__ must match tui/Cargo.toml");

const flakeNix = fs.readFileSync(path.join(repoRoot, "flake.nix"), "utf8");
const flakeVersion = flakeNix.match(/version\s*=\s*"([^"]+)"/)?.[1];
assert.equal(flakeVersion, cargoVersion, "flake.nix version must match tui/Cargo.toml");

// 2. Test prepare-packages.mjs and wrapper resolution in a temp directory
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "sidetty-npm-test-"));
try {
  const stubBin = path.join(tmp, "stub-sidetty-tui");
  fs.writeFileSync(
    stubBin,
    `#!/bin/sh\necho "sidetty-tui ${cargoVersion} $*"\n`,
    { mode: 0o755 }
  );

  const outDir = path.join(tmp, "out");
  execFileSync(
    process.execPath,
    [
      path.join(repoRoot, "npm", "scripts", "prepare-packages.mjs"),
      "--version",
      `v${cargoVersion}`,
      "--x64-bin",
      stubBin,
      "--arm64-bin",
      stubBin,
      "--out-dir",
      outDir,
    ],
    { stdio: "inherit" }
  );

  for (const name of ["sidetty-linux-x64", "sidetty-linux-arm64", "sidetty"]) {
    const p = JSON.parse(fs.readFileSync(path.join(outDir, name, "package.json"), "utf8"));
    assert.equal(p.version, cargoVersion);
    assert.ok(fs.existsSync(path.join(outDir, name, "LICENSE")));
  }

  // The package installs only `sidetty-tui`: the `sidetty` command belongs to the desktop app
  // (install-gtk.sh), and a second one would shadow it depending on PATH order. With a single bin
  // entry, `npx sidetty` still runs it.
  const mainBin = JSON.parse(fs.readFileSync(path.join(outDir, "sidetty", "package.json"), "utf8")).bin;
  assert.deepEqual(Object.keys(mainBin), ["sidetty-tui"], "npm package must only install sidetty-tui");

  // Wire up node_modules layout like npm does and execute wrapper
  const nm = path.join(outDir, "sidetty", "node_modules");
  fs.mkdirSync(nm, { recursive: true });
  fs.symlinkSync(path.join(outDir, "sidetty-linux-x64"), path.join(nm, "sidetty-linux-x64"));
  fs.symlinkSync(path.join(outDir, "sidetty-linux-arm64"), path.join(nm, "sidetty-linux-arm64"));

  const out = execFileSync(
    process.execPath,
    [path.join(outDir, "sidetty", "bin", "sidetty.js"), "--version"],
    { encoding: "utf8" }
  ).trim();
  assert.equal(out, `sidetty-tui ${cargoVersion} --version`);
  console.log(`npm wrapper & version parity tests passed (v${cargoVersion})`);
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
