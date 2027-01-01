import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { type BlockDevice, FlushTracker, bundledBoot, createImageFromKwsparse, createKernel, openDisk } from "unkernel/node";
import { stop } from "../src/save.ts";

// The Linux of the npm package alone, without a distribution: it mounts the same disk as the page's.
const { cmdline, datadisk } = bundledBoot(await WebAssembly.compile(readFileSync(new URL(import.meta.resolve("unkernel/unkernel.wasm")))));

/** Linux on the disk `path`, which hears late that a flush is over, as on a busy computer. */
async function boot(path: string) {
  const file = await openDisk(path);
  const flushes = new FlushTracker();
  const slow = {
    async flush() {
      const one = flushes.begin();
      await file.flush?.();
      flushes.done(one);
      await sleep(50);
    },
    whenFlushed: (after: number) => flushes.whenFlushed(after),
  };
  const disk = new Proxy(file, {
    get(_, name) {
      if (name === "flushSeq") return flushes.flushSeq;
      const value = Reflect.get(name in slow ? slow : file, name);
      return typeof value === "function" ? value.bind(file) : value;
    },
  }) as BlockDevice;
  return createKernel({ disks: [disk], cmdline: `${cmdline} kw.root=base`, memoryMiB: 256, log: () => {} });
}

test("a file written just before Linux stops is there when it starts again", async () => {
  const dir = mkdtempSync(join(tmpdir(), "save-"));
  try {
    const path = join(dir, "disk");
    await createImageFromKwsparse(path, datadisk as Uint8Array);
    const vm = await boot(path);
    await vm.exec("sh", ["-c", "echo 42 > /data/file"]);
    await stop(vm);
    const next = await boot(path);
    const { stdout, stderr } = await next.exec("cat", ["/data/file"]);
    await next.stop();
    assert.equal(stdout + stderr, "42\n");
  } finally {
    rmSync(dir, { recursive: true });
  }
});
