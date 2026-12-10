import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  /**
   * Emits .next/standalone with its own server.js and a minimal node_modules,
   * so the desktop shell can run the backend as a child process without a
   * package install on the machine it ships to.
   */
  output: "standalone",

  /**
   * Standalone tracing copies the project root, which would pull the desktop
   * shell's Rust build directory and the local scratch workspaces into the
   * output. None of it is read at runtime, and src-tauri/target alone is
   * gigabytes, so the build grows on every run until it is excluded here.
   */
  outputFileTracingExcludes: {
    "*": ["src-tauri/**", ".compressed/**", ".downloads/**"],
  },
};

export default nextConfig;
