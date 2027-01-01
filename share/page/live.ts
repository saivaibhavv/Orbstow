// Hears about changes of the link while the page is open.
import type { Progress } from "../src/types";

const BEAT = 45_000;
const HIDDEN = 60_000;

/** `hello` is sent with every new connection. Calls `changed` whenever there may be something new, and `progress` while the sender still uploads. Connects again on its own. */
export function listen(url: string, changed: () => void, progress: (p: Progress) => void, hello: () => string | null) {
  let ws: WebSocket | null = null;
  let tries = 0;
  let missed = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let rest: ReturnType<typeof setTimeout> | undefined;

  const open = () => {
    clearTimeout(retry);
    if (ws) return;
    if (document.hidden) return void (missed = true);
    const [mine, started] = [new WebSocket(url), Date.now()];
    let beat: ReturnType<typeof setInterval> | undefined;
    let answered = true;
    ws = mine;
    mine.onopen = () => {
      tries = 0;
      const first = hello();
      if (first) mine.send(first);
      // Something may have changed while nobody listened.
      if (missed || Date.now() - started > 2_000) changed();
      missed = false;
      beat = setInterval(() => {
        // After a change of network a connection can be dead without notice.
        if (!answered) return end();
        answered = false;
        mine.send("ping");
      }, BEAT);
    };
    mine.onmessage = (e) => {
      answered = true;
      const text = String(e.data);
      if (text.startsWith("{")) progress(JSON.parse(text) as Progress);
      else if (text !== "pong") changed();
    };
    const end = () => {
      clearInterval(beat);
      mine.onclose = null;
      mine.close();
      if (ws !== mine) return;
      ws = null;
      missed = true;
      if (!document.hidden) retry = setTimeout(open, Math.min(60_000, 1_000 * 2 ** tries++) * (0.75 + Math.random() / 2));
    };
    mine.onclose = end;
  };

  document.addEventListener("visibilitychange", () => {
    clearTimeout(rest);
    if (document.hidden) {
      // A tab in the background needs no connection.
      rest = setTimeout(() => ws?.close(), HIDDEN);
    } else if (!ws) {
      tries = 0;
      open();
    }
  });
  addEventListener("online", () => {
    tries = 0;
    open();
  });
  open();
  return {
    ready: () => ws?.readyState === WebSocket.OPEN,
    say: (text: string | null) => {
      if (text && ws?.readyState === WebSocket.OPEN) ws.send(text);
    },
  };
}
