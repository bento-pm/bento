import { copyFileSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { brotliCompressSync, constants } from "node:zlib";
import { defineConfig } from "vite";

export default defineConfig({
  base: "/shell/",
  // unkernel finds its kernel and its worker next to its own files.
  optimizeDeps: { exclude: ["unkernel"] },
  build: { target: "esnext", chunkSizeWarningLimit: 1000 },
  plugins: [
    {
      name: "finish",
      apply: "build",
      closeBundle() {
        const at = "dist/assets";
        // bento-shell serves the `.br` of a file to whoever takes it: the kernel is 13 MB.
        for (const name of readdirSync(at).filter((name) => /\.(js|css|wasm)$/.test(name))) {
          const params = { [constants.BROTLI_PARAM_QUALITY]: 9 };
          writeFileSync(`${at}/${name}.br`, brotliCompressSync(readFileSync(`${at}/${name}`), { params }));
        }
        // The kernel is GPL-2.0: its license and where its sources are go with it.
        for (const name of ["LICENSE", "THIRD-PARTY.md"]) copyFileSync(`node_modules/unkernel/${name}`, `${at}/unkernel-${name}`);
      },
    },
  ],
});
