#!/usr/bin/env node
"use strict";

const { spawn } = require("child_process");

const REPO_URL = "https://github.com/LambertMondo/sidetty";

const PLATFORM_PACKAGES = {
  "linux:x64": "sidetty-linux-x64",
  "linux:arm64": "sidetty-linux-arm64",
};

function resolveBinary() {
  if (process.env.SIDETTY_BIN) {
    return process.env.SIDETTY_BIN;
  }

  if (process.platform !== "linux") {
    console.error(
      `sidetty currently supports Linux (x86_64 and aarch64) only (detected: ${process.platform}/${process.arch}).\n` +
        `Contributions for macOS/Windows ports are welcome: ${REPO_URL}`
    );
    process.exit(1);
  }

  const key = `${process.platform}:${process.arch}`;
  const pkgName = PLATFORM_PACKAGES[key];
  if (!pkgName) {
    console.error(
      `Unsupported Linux architecture for prebuilt sidetty binary: ${process.arch}.\n` +
        `You can build from source with Cargo: cargo install sidetty-tui --locked\n` +
        `See ${REPO_URL}/blob/main/docs/build-tui.md`
    );
    process.exit(1);
  }

  try {
    return require.resolve(`${pkgName}/bin/sidetty-tui`);
  } catch (err) {
    console.error(
      `Could not find the prebuilt binary package "${pkgName}".\n` +
        `If you installed with --no-optional, reinstall without it, or install directly via:\n` +
        `  curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh\n` +
        `Details: ${err.message}`
    );
    process.exit(1);
  }
}

const binPath = resolveBinary();
const child = spawn(binPath, process.argv.slice(2), { stdio: "inherit" });

// Let the interactive TUI / embedded shells handle Ctrl+C directly.
process.on("SIGINT", () => {});

for (const sig of ["SIGTERM", "SIGHUP"]) {
  process.on(sig, () => {
    if (!child.killed) {
      child.kill(sig);
    }
  });
}

child.on("error", (err) => {
  console.error(`Failed to launch ${binPath}: ${err.message}`);
  process.exit(1);
});

child.on("exit", (code, signal) => {
  if (signal) {
    process.kill(process.pid, signal);
  } else {
    process.exit(code ?? 0);
  }
});
