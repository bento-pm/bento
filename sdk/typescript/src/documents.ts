// The description of an issue, a project or an initiative, or the text of a doc, written with others over the live WebSocket (ADR-0005). It is a Yjs
// document whose text named `markdown` is the Markdown of the description; the server speaks Yjs v1, base64 in JSON.
import WebSocket from "ws";
import * as Y from "yjs";

import type { LiveMessage, LiveRequest } from "./client/types.gen.ts";

/** What the server sent: not to be sent back. */
const REMOTE = Symbol("bento");
/** An update that holds nothing, in v1. */
const NOTHING = 2;

export interface DocumentOptions {
  /** Where the server is, such as `https://bento.example.com`. */
  baseUrl: string;
  /** An API key that reads and writes: `bento_…`. One that only reads cannot connect. */
  token: string;
  /** Id of the workspace. */
  workspace: string;
  /** Id or identifier of the issue, such as `ENG-123`; `project:<id>` or `initiative:<id>` for their description;
   * `doc:<id>` for the text of a doc. */
  issue: string;
  /** A copy kept from before: what it has and the server lacks is sent. */
  doc?: Y.Doc;
}

export interface BentoDocument {
  doc: Y.Doc;
  /** The Markdown of the description. Write in it: the others see it as you type. */
  text: Y.Text;
  /** Resolves once the copy is in step with the server; rejects if it may not be opened. */
  ready: Promise<void>;
  /** Resolves once the server has saved every edit made so far. */
  saved(): Promise<void>;
  close(): void;
}

class Closed extends Error {}

type Heard = Extract<LiveMessage, { type: "document" | "edits" | "document_closed" }>;

/** The messages read here, with the fields read checked: the server is on the other side of a socket. Anything else
 * is dropped. */
export function heardOf(data: string): Heard | undefined {
  let m: unknown;
  try {
    m = JSON.parse(data);
  } catch {
    return undefined;
  }
  if (typeof m !== "object" || m === null || !("type" in m) || !("issue" in m) || typeof m.issue !== "string") {
    return undefined;
  }
  const issue = m.issue;
  const isText = (v: unknown): v is string => typeof v === "string";
  if (m.type === "document" && "update" in m && isText(m.update) && "has" in m && isText(m.has)) {
    return { type: "document", issue, update: m.update, has: m.has };
  }
  if (m.type === "edits" && "updates" in m && Array.isArray(m.updates) && m.updates.every(isText)) {
    return { type: "edits", issue, updates: m.updates };
  }
  if (m.type === "document_closed") return { type: "document_closed", issue };
  return undefined;
}

const bytes = (text: string) => new Uint8Array(Buffer.from(text, "base64"));
const base64 = (data: Uint8Array) => Buffer.from(data).toString("base64");

/** Opens the description of an issue to read and write it as others do in the app. Node only: browsers of other sites
 * cannot use an API key.
 *
 * shortcut: a lost connection ends it, edits made after are not sent; open it again with the same `doc` to send them.
 * Reconnect by itself when a long-running program needs it. */
export function openDocument(options: DocumentOptions): BentoDocument {
  const doc = options.doc ?? new Y.Doc();
  const text = doc.getText("markdown");
  // What the server holds, as far as it said.
  const server = new Y.Doc();
  let name = options.issue;
  let open = false;
  let closed: Error | undefined;
  const waiting: Array<{ resolve: () => void; reject: (e: Error) => void }> = [];

  const url = new URL(`/api/v1/workspaces/${encodeURIComponent(options.workspace)}/live`, options.baseUrl);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  const socket = new WebSocket(url, { headers: { Authorization: `Bearer ${options.token}` } });
  const send = (request: LiveRequest) => socket.send(JSON.stringify(request));

  const started = Promise.withResolvers<void>();
  const ready = started.promise;
  // Whoever does not wait for it still hears of a failure through `saved`.
  ready.catch(() => {});

  const unsaved = () => Y.encodeStateAsUpdate(doc, Y.encodeStateVector(server)).length > NOTHING;
  const settle = () => {
    const why = closed;
    if (why) {
      waiting.splice(0).forEach((w) => w.reject(why));
    } else if (open && !unsaved()) {
      waiting.splice(0).forEach((w) => w.resolve());
    }
  };
  const end = (why: Error) => {
    closed ??= why;
    started.reject(closed);
    settle();
  };
  const heard = (update: Uint8Array) => {
    Y.applyUpdate(server, update);
    Y.applyUpdate(doc, update, REMOTE);
  };

  doc.on("update", (update: Uint8Array, origin: unknown) => {
    if (origin !== REMOTE && open && !closed) {
      send({ type: "edit", issue: name, update: base64(update) });
    }
  });

  // Without `has`: the server sends all it holds, which is how `server` knows it.
  socket.on("open", () => send({ type: "open", issue: options.issue }));
  socket.on("message", (data) => {
    const message = heardOf(String(data));
    switch (message?.type) {
      case "document": {
        name = message.issue;
        heard(bytes(message.update));
        open = true;
        // What was written here and the server lacks.
        const missing = Y.encodeStateAsUpdate(doc, bytes(message.has));
        if (missing.length > NOTHING) {
          send({ type: "edit", issue: name, update: base64(missing) });
        }
        started.resolve();
        break;
      }
      case "edits":
        if (message.issue === name) {
          message.updates.forEach((update) => heard(bytes(update)));
        }
        break;
      case "document_closed":
        if (message.issue === name || message.issue === options.issue) {
          end(new Closed(`The document of ${options.issue} cannot be opened, or written in, with this key.`));
          socket.close();
        }
        return;
      default:
        return;
    }
    settle();
  });
  socket.on("error", (e) => end(e));
  socket.on("close", (code) => end(new Closed(`The connection closed (${code}).`)));

  return {
    doc,
    text,
    ready,
    saved: () =>
      new Promise((resolve, reject) => {
        waiting.push({ resolve, reject });
        settle();
      }),
    close: () => {
      if (open && !closed) {
        send({ type: "close", issue: name });
      }
      end(new Closed("Closed."));
      socket.close();
    },
  };
}
