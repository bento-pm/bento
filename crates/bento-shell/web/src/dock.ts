// Bento around this page, when it is in its dock (#297). What they say to each other is in crates/bento-app/web/dock.js.
type Said = { bento: "state"; title: string; running: boolean } | { bento: "leave" } | { bento: "closed" };

/** Only Bento's own address may frame this page, by its Content-Security-Policy. */
export const docked = window.parent !== window;

export function tell(said: Said): void {
  if (docked) window.parent.postMessage(said, location.origin);
}

export function onDock(asked: "enter" | "close", then: () => void): void {
  addEventListener("message", ({ source, origin, data }) => {
    if (docked && source === window.parent && origin === location.origin && data?.bento === asked) then();
  });
}
