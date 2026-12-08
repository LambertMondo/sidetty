#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..", "..");
const mainPkgSrc = path.join(repoRoot, "npm", "sidetty");

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i++) {
    const key = argv[i];
    if (key.startsWith("--")) {
      const val = argv[i + 1];
      if (!val || val.startsWith("--")) {
        throw new Error(`Missing value for ${key}`);
      }
      args[key.slice(2)] = val;
      i++;
    } else {
      throw new Error(`Unexpected argument: ${key}`);
    }
  }
  return args;
}

const args = parseArgs(process.argv.slice(2));
const rawVersion = args.version;
if (!rawVersion) {
  throw new Error(
    "Usage: prepare-packages.mjs --version <X.Y.Z> --x64-bin <path> --arm64-bin <path> --out-dir <dir>"
  );
}
const version = rawVersion.replace(/^v/, "");
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
  throw new Error(`Invalid semver version: ${rawVersion}`);
}

const x64Bin = args["x64-bin"];
const arm64Bin = args["arm64-bin"];
const outDir = path.resolve(args["out-dir"] || path.join(repoRoot, "npm", "dist"));

if (!x64Bin || !arm64Bin) {
  throw new Error("Both --x64-bin and --arm64-bin are required");
}
for (const [label, binPath] of [
  ["x64", x64Bin],
  ["arm64", arm64Bin],
]) {
  if (!fs.existsSync(binPath)) {
    throw new Error(`Missing ${label} binary: ${binPath}`);
  }
  const stat = fs.statSync(binPath);
  if (!stat.isFile() || stat.size === 0) {
    throw new Error(`Invalid ${label} binary (not a non-empty file): ${binPath}`);
  }
}

const licenseSrc = path.join(repoRoot, "LICENSE");
fs.rmSync(outDir, { recursive: true, force: true });
fs.mkdirSync(outDir, { recursive: true });

const basePkg = JSON.parse(
  fs.readFileSync(path.join(mainPkgSrc, "package.json"), "utf8")
);

const platformTargets = [
  { name: "sidetty-linux-x64", cpu: "x64", bin: x64Bin },
  { name: "sidetty-linux-arm64", cpu: "arm64", bin: arm64Bin },
];

for (const target of platformTargets) {
  const pkgDir = path.join(outDir, target.name);
  const binDir = path.join(pkgDir, "bin");
  fs.mkdirSync(binDir, { recursive: true });

  const destBin = path.join(binDir, "sidetty-tui");
  fs.copyFileSync(target.bin, destBin);
  fs.chmodSync(destBin, 0o755);
  fs.copyFileSync(licenseSrc, path.join(pkgDir, "LICENSE"));

  const platformPkg = {
    name: target.name,
    version,
    description: `Prebuilt Linux (${target.cpu}) binary for sidetty-tui`,
    license: basePkg.license,
    repository: basePkg.repository,
    homepage: basePkg.homepage,
    os: ["linux"],
    cpu: [target.cpu],
    libc: ["glibc"],
    files: ["bin/sidetty-tui", "LICENSE"],
  };
  fs.writeFileSync(
    path.join(pkgDir, "package.json"),
    JSON.stringify(platformPkg, null, 2) + "\n"
  );
}

// Prepare main wrapper package
const mainOut = path.join(outDir, "sidetty");
fs.mkdirSync(path.join(mainOut, "bin"), { recursive: true });
fs.copyFileSync(
  path.join(mainPkgSrc, "bin", "sidetty.js"),
  path.join(mainOut, "bin", "sidetty.js")
);
fs.chmodSync(path.join(mainOut, "bin", "sidetty.js"), 0o755);
fs.copyFileSync(
  path.join(mainPkgSrc, "README.md"),
  path.join(mainOut, "README.md")
);
fs.copyFileSync(licenseSrc, path.join(mainOut, "LICENSE"));

const mainPkg = {
  ...basePkg,
  version,
  optionalDependencies: {
    "sidetty-linux-x64": version,
    "sidetty-linux-arm64": version,
  },
};
fs.writeFileSync(
  path.join(mainOut, "package.json"),
  JSON.stringify(mainPkg, null, 2) + "\n"
);

console.log(`Prepared npm packages for v${version} in ${outDir}:`);
for (const dir of ["sidetty-linux-x64", "sidetty-linux-arm64", "sidetty"]) {
  console.log(`  - ${dir}`);
}
