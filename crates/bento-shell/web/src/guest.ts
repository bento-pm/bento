import { autoMemoryMiB, createKernel, type HostCommand, type KernelHandle, resetDataDisk } from "unkernel";
import { t } from "./text.ts";

const GIB = 1024 ** 3;

/** The disk of the image, from the setting `image` of the agent or the one that comes with this bento-shell. */
export async function imageOf(setting: unknown): Promise<string> {
  // `<name>/<file>` under the images of the server, never another address.
  if (typeof setting === "string" && /^[\w-][\w.-]*\/[\w-][\w.-]*$/.test(setting)) return `/shell/images/${setting}`;
  if (setting !== undefined && setting !== null && setting !== "") throw new Error(`image: ${String(setting)}`);
  const answer = await fetch("/shell/image.json");
  if (!answer.ok) throw new Error(`image.json: HTTP ${answer.status}`);
  return ((await answer.json()) as { distro: string }).distro;
}

export interface Guest {
  image: string;
  /** The name of the person's disk. */
  disk: string;
  /** The Wisp server, for this session. */
  network: string;
  command: HostCommand;
  onDiskError(error: unknown): void;
}

export function boot({ image, disk, network, command, onDiskError }: Guest): Promise<KernelHandle> {
  const { protocol, host } = location;
  return createKernel({
    worker: true,
    distro: image,
    disks: [{ kind: "data", template: "bundled", backend: "opfs", name: disk, size: 16 * GIB }],
    onDiskError: (_, error) => onDiskError(error),
    net: { kind: "net", backend: { kind: "wisp", servers: `${protocol === "https:" ? "wss" : "ws"}://${host}${network}` } },
    memoryMiB: autoMemoryMiB().mib,
    zswap: true,
    // Several take an isolated page, which a frame is not (#289).
    cpus: crossOriginIsolated ? Math.min(4, navigator.hardwareConcurrency) : 1,
    commands: { bento: command },
    log: (line) => console.info(line),
  });
}

/** Linux writes to its disk up to 30 seconds late: a page closed before that loses it. */
export const save = (vm: KernelHandle): Promise<unknown> => vm.sync({ timeout: 30_000 }).catch(() => false);

export async function stop(vm: KernelHandle): Promise<void> {
  await save(vm);
  await vm.stop();
}

export const clear = (disk: string): Promise<void> => resetDataDisk({ name: disk, backend: "opfs" });

/** Keeps the disk for this page. While another has it, says for which issue, and waits. */
export async function lockDisk(disk: string, issue: string, say: (text: string) => void): Promise<void> {
  const name = `bento-shell:disk:${disk}`;
  const forever = new Promise<never>(() => {});
  await new Promise<void>((held, failed) => {
    const hold = () => {
      localStorage.setItem(name, issue);
      held();
      return forever;
    };
    const wait = async () => {
      const free = await navigator.locks.request(name, { ifAvailable: true }, (lock) => (lock ? hold() : false));
      if (free === false) {
        say(t("elsewhere", { issue: localStorage.getItem(name) ?? "?" }));
        await navigator.locks.request(name, hold);
      }
    };
    wait().catch(failed);
  });
}
