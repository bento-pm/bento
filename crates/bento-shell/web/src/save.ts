import type { KernelHandle } from "unkernel";

/**
 * Linux writes to its disk late: a page closed before that loses it. Its own `sync` ends once all of it is there, while
 * `vm.sync()` may come back after the first of several writes: only for a guest that starts no program any more.
 */
export async function save(vm: KernelHandle): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise((then) => (timer = setTimeout(then, 30_000)));
  await Promise.race([vm.exec("sync").catch(() => vm.sync()).catch(() => {}), late]);
  clearTimeout(timer);
}

export async function stop(vm: KernelHandle): Promise<void> {
  await save(vm);
  await vm.stop();
}
