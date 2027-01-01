// The controls for films and music. The browser only plays; everything that is seen is made here.
import { clock, h, icon, keep, retool, tool, waiting } from "./dom";

const IDLE = 2_600;
const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];
const PLACES = "places";

export interface Options {
  name: string;
  /** Under this name the place in the film is remembered. */
  id: string;
  /** Where to go on, after the file was changed. */
  from?: { time: number; playing: boolean };
  subtitles?: string;
  prev?: () => void;
  next?: () => void;
  /** Shows the file again from this place. */
  retry: (from: { time: number; playing: boolean }) => void;
}

export interface Player {
  root: HTMLElement;
  /** Artist and picture of a song, which are found later. */
  tags(title: string | undefined, by: string | undefined, art: string | undefined): void;
  stop(): void;
}

type Places = Record<string, [time: number, when: number]>;
const places = (): Places => {
  try {
    return JSON.parse(keep.get(PLACES) ?? "{}") as Places;
  } catch {
    return {};
  }
};
function remember(id: string, time: number | null) {
  const all = places();
  if (time === null) delete all[id];
  else all[id] = [Math.floor(time), Date.now()];
  const newest = Object.entries(all).sort((a, b) => b[1][1] - a[1][1]);
  keep.set(PLACES, JSON.stringify(Object.fromEntries(newest.slice(0, 60))));
}

export function player(el: HTMLVideoElement | HTMLAudioElement, o: Options): Player {
  const film = el instanceof HTMLVideoElement;
  const page = document.documentElement;
  const touch = matchMedia("(hover: none)").matches;
  const end = new AbortController();
  const { signal } = end;
  const on = <T extends EventTarget>(t: T, types: string, f: (e: any) => void, more: AddEventListenerOptions = {}) =>
    types.split(" ").forEach((type) => t.addEventListener(type, f, { signal, ...more }));

  // ── Parts ─────────────────────────────────────────────────────────────────

  const play = tool("play", "Play", () => toggle(), { class: "tool play" });
  const back = h("button", { type: "button", class: "tool jump", "aria-label": "Back 10 seconds", title: "Back 10 seconds", onclick: () => jump(-10) }, icon("again"), h("i", {}, "10"));
  const ahead = h("button", { type: "button", class: "tool jump", "aria-label": "Ahead 10 seconds", title: "Ahead 10 seconds", onclick: () => jump(10) }, icon("ahead"), h("i", {}, "10"));
  const line = h("input", { type: "range", class: "line", min: 0, max: 1, step: "any", value: 0, "aria-label": "Position" });
  const bubble = h("output", { class: "bubble", hidden: true });
  const track = h("div", { class: "track" }, line, bubble);
  const [past, whole] = [h("span", {}, "0:00"), h("span", {}, "0:00")];
  const mute = tool("loud", "Mute", () => (el.muted = !el.muted));
  const loud = h("input", { type: "range", class: "loud", min: 0, max: 1, step: 0.05, "aria-label": "Volume" });
  const volume = h("div", { class: "volume" }, mute, touch ? null : loud);
  const speed = h("button", { type: "button", class: "tool speed", "aria-haspopup": "menu", "aria-expanded": "false", title: "Speed", onclick: () => menu() });
  const spin = h("div", { class: "busy", hidden: true }, waiting());
  const notes = h("div", { class: "flash", "aria-hidden": "true" });

  const words = o.subtitles && film ? tool("captions", "Subtitles", () => captions(), { "aria-pressed": "false" }) : null;
  const pip = film && document.pictureInPictureEnabled ? tool("pip", "Small window", () => void small(), { class: "tool small-window" }) : null;
  const full = film ? tool("full", "Full screen", () => void wide()) : null;

  const places_ = h("div", { class: "times" }, past, film ? " / " : null, whole);
  const big = h("button", { type: "button", class: "big-play", "aria-label": "Play", onclick: () => toggle() }, icon("play"));
  const art = h("div", { class: "art" }, icon("sound"));
  const title = h("h1", {}, o.name);
  const by = h("p", {});
  const shade = h("div", { class: "shade", "aria-hidden": "true" });

  const root = film
    ? h(
        "div",
        { class: "film" },
        el,
        spin,
        notes,
        big,
        h(
          "div",
          { class: "controls" },
          track,
          h("div", { class: "line-up" }, play, back, ahead, volume, places_, h("span", { class: "gap" }), words, speed, pip, full),
        ),
      )
    : h(
        "div",
        { class: "song" },
        shade,
        h(
          "div",
          { class: "deck" },
          art,
          h("div", { class: "what" }, title, by),
          track,
          places_,
          h(
            "div",
            { class: "line-up" },
            o.prev || o.next ? tool("first", "Previous", () => o.prev?.(), { disabled: !o.prev }) : null,
            back,
            play,
            ahead,
            o.prev || o.next ? tool("last", "Next", () => o.next?.(), { disabled: !o.next }) : null,
          ),
          h("div", { class: "line-up low" }, volume, h("span", { class: "gap" }), speed),
          el,
        ),
      );
  // The parts are in place first, and only then the browser may play.
  el.removeAttribute("controls");

  // ── Playing ───────────────────────────────────────────────────────────────

  const start = () => void el.play().catch((e: Error) => e.name === "NotAllowedError" && paint());
  const toggle = () => (el.paused || el.ended ? start() : el.pause());
  const length = () => (Number.isFinite(el.duration) ? el.duration : 0);
  const go = (t: number) => {
    el.currentTime = Math.max(0, Math.min(t, Math.max(0, length() - 0.1)));
    draw();
  };
  const jump = (by: number) => {
    go(el.currentTime + by);
    flash(`${by > 0 ? "+" : "−"}${Math.abs(by)} s`, by > 0 ? "right" : "left");
    wake();
  };
  const flash = (text: string, side = "") => {
    notes.replaceChildren(h("b", { class: side }, text));
  };
  const setVolume = (v: number) => {
    el.muted = false;
    el.volume = Math.max(0, Math.min(1, v));
  };
  const setSpeed = (v: number) => {
    el.playbackRate = el.defaultPlaybackRate = v;
    speed.textContent = `${v}×`;
    speed.setAttribute("aria-label", `Speed ${v}`);
  };

  const small = async () => {
    try {
      if (document.pictureInPictureElement) await document.exitPictureInPicture();
      else await (el as HTMLVideoElement).requestPictureInPicture();
    } catch {
      // Not ready yet, or not allowed.
    }
  };
  const wide = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else if (page.requestFullscreen) await page.requestFullscreen();
      // iPhones only know full screen for the film itself.
      else (el as unknown as { webkitEnterFullscreen?: () => void }).webkitEnterFullscreen?.();
    } catch {
      // Not allowed here.
    }
  };

  // ── Subtitles ─────────────────────────────────────────────────────────────

  let text: TextTrack | null = null;
  let words_url = "";
  const captions = () => {
    if (!text || !words) return;
    const show = text.mode !== "showing";
    text.mode = show ? "showing" : "hidden";
    words.setAttribute("aria-pressed", String(show));
    keep.set("captions", show ? "on" : "off");
  };
  if (o.subtitles && words) {
    words.hidden = true;
    void fetch(o.subtitles)
      .then((r) => (r.ok ? r.text() : Promise.reject(new Error(String(r.status)))))
      .then((raw) => {
        if (signal.aborted) return;
        words_url = URL.createObjectURL(new Blob([toVtt(raw)], { type: "text/vtt" }));
        const t = h("track", { kind: "subtitles", label: "Subtitles", src: words_url });
        el.append(t);
        text = t.track;
        words.hidden = false;
        text.mode = "hidden";
        if (keep.get("captions") !== "off") captions();
      })
      .catch((e) => console.warn("No subtitles:", e));
  }

  // ── What is seen ──────────────────────────────────────────────────────────

  let dragging = false;
  const draw = () => {
    const [d, t] = [length(), dragging ? Number(line.value) : el.currentTime];
    if (!dragging) line.value = String(t);
    let loaded = t;
    for (let i = 0; i < el.buffered.length; i++) if (el.buffered.start(i) <= t + 0.5) loaded = Math.max(loaded, el.buffered.end(i));
    line.style.setProperty("--at", `${d ? (t / d) * 100 : 0}%`);
    line.style.setProperty("--ready", `${d ? (loaded / d) * 100 : 0}%`);
    past.textContent = clock(t);
    line.setAttribute("aria-valuetext", `${clock(t)} of ${clock(d)}`);
  };
  const paint = () => {
    const done = el.ended;
    retool(play, done ? "again" : el.paused ? "play" : "pause", done ? "Play again" : el.paused ? "Play" : "Pause");
    big.hidden = !el.paused && !done;
    big.setAttribute("aria-label", done ? "Play again" : "Play");
    big.replaceChildren(icon(done ? "again" : "play"));
    root.classList.toggle("playing", !el.paused);
    const silent = el.muted || el.volume === 0;
    retool(mute, silent ? "mute" : el.volume < 0.5 ? "quiet" : "loud", silent ? "Sound on" : "Mute");
    loud.value = String(silent ? 0 : el.volume);
    loud.style.setProperty("--at", `${Number(loud.value) * 100}%`);
    const d = length();
    line.max = String(d || 1);
    whole.textContent = clock(d);
    draw();
  };
  let frame = 0;
  const run = () => {
    draw();
    if (!el.paused && !signal.aborted) frame = requestAnimationFrame(run);
  };

  // The controls leave while a film plays and nobody moves.
  let rest: ReturnType<typeof setTimeout> | undefined;
  const wake = () => {
    page.classList.remove("idle");
    clearTimeout(rest);
    if (!film) return;
    rest = setTimeout(() => {
      const busy = dragging || root.querySelector(".menu") || document.querySelector(".side") || root.querySelector(".controls:hover, :focus-visible");
      if (busy && !el.paused) return wake();
      if (!el.paused) page.classList.add("idle");
    }, IDLE);
  };

  on(el, "play playing pause ended volumechange durationchange loadedmetadata", paint);
  on(el, "play playing", () => {
    cancelAnimationFrame(frame);
    run();
    wake();
  });
  on(el, "pause ended", wake);
  on(el, "timeupdate progress seeked", draw);
  let late: ReturnType<typeof setTimeout> | undefined;
  on(el, "waiting seeking", () => {
    clearTimeout(late);
    late = setTimeout(() => (spin.hidden = false), 250);
  });
  on(el, "playing seeked canplay pause", () => {
    clearTimeout(late);
    spin.hidden = true;
  });
  on(el, "volumechange", () => {
    keep.set("volume", String(el.volume));
    keep.set("muted", el.muted ? "1" : "0");
  });
  on(el, "ended", () => {
    remember(o.id, null);
    if (!film) o.next?.();
  });
  on(document, "fullscreenchange", () => full && retool(full, document.fullscreenElement ? "small" : "full", document.fullscreenElement ? "Leave full screen" : "Full screen"));

  // Dragging asks for a place only when the hand rests. Every place costs a request.
  let soon: ReturnType<typeof setTimeout> | undefined;
  on(line, "input", () => {
    dragging = true;
    draw();
    clearTimeout(soon);
    soon = setTimeout(() => (el.currentTime = Number(line.value)), 180);
  });
  on(line, "change", () => {
    clearTimeout(soon);
    dragging = false;
    go(Number(line.value));
  });
  on(track, "pointermove", (e: PointerEvent) => {
    const r = line.getBoundingClientRect();
    const x = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
    bubble.hidden = !length();
    bubble.textContent = clock(x * length());
    bubble.style.left = `${Math.max(24, Math.min(r.width - 24, x * r.width))}px`;
  });
  on(track, "pointerleave pointerup pointercancel", () => (bubble.hidden = true));
  on(loud, "input", () => setVolume(Number(loud.value)));

  if (film) {
    on(page, "pointermove pointerdown", wake);
    let tapped = 0;
    on(el, "pointerup", (e: PointerEvent) => {
      if (e.button !== 0) return;
      const r = el.getBoundingClientRect();
      const x = (e.clientX - r.left) / r.width;
      const twice = e.timeStamp - tapped < 300;
      tapped = e.timeStamp;
      if (e.pointerType !== "touch") {
        // A double click is two changes and full screen.
        toggle();
        if (twice) void wide();
      } else if (twice && (x < 0.35 || x > 0.65)) {
        jump(x < 0.5 ? -10 : 10);
        tapped = e.timeStamp;
      } else if (!el.paused && !page.classList.contains("idle")) {
        // `pointerdown` has just woken the controls, so a tap while they are seen hides them.
        if (seen) page.classList.add("idle");
      }
    });
    let seen = false;
    page.addEventListener("pointerdown", () => (seen = !page.classList.contains("idle")), { signal, capture: true });
  }

  // ── Speed ─────────────────────────────────────────────────────────────────

  let closeMenu: (() => void) | null = null;
  const menu = () => {
    if (closeMenu) return closeMenu();
    const close = () => {
      closeMenu = null;
      list.remove();
      speed.setAttribute("aria-expanded", "false");
      away.abort();
    };
    const away = new AbortController();
    const list = h(
      "div",
      { class: "menu", role: "menu", "aria-label": "Speed" },
      ...SPEEDS.map((v) =>
        h(
          "button",
          {
            type: "button", role: "menuitemradio", "aria-checked": String(el.playbackRate === v),
            onclick: () => {
              setSpeed(v);
              keep.set("speed", String(v));
              close();
              speed.focus({ focusVisible: false } as FocusOptions);
            },
          },
          icon("check"),
          v === 1 ? "Normal" : `${v}×`,
        ),
      ),
    );
    speed.after(list);
    closeMenu = close;
    speed.setAttribute("aria-expanded", "true");
    list.querySelector<HTMLElement>('[aria-checked="true"]')?.focus({ preventScroll: true });
    document.addEventListener("pointerdown", (e) => !list.contains(e.target as Node) && !speed.contains(e.target as Node) && close(), { signal: away.signal });
    list.addEventListener("keydown", (e) => {
      const all = [...list.children] as HTMLElement[];
      const at = all.indexOf(document.activeElement as HTMLElement);
      if (e.key === "ArrowDown") all[(at + 1) % all.length]!.focus();
      else if (e.key === "ArrowUp") all[(at - 1 + all.length) % all.length]!.focus();
      else if (e.key === "Escape") close(), speed.focus();
      else if (e.key === "Tab") return close();
      else return;
      e.preventDefault();
      e.stopPropagation();
    });
  };

  // ── Keys ──────────────────────────────────────────────────────────────────

  on(window, "keydown", (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
    const at = e.target as HTMLElement;
    if (at.closest?.(".menu, .side") || (at instanceof HTMLInputElement && at.type !== "range")) return;
    const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
    const pressed = at.closest?.("button, a");
    if ((k === " " || k === "Enter") && pressed) return;
    if (k === " " || k === "k") toggle();
    else if (k === "ArrowLeft") jump(-5);
    else if (k === "ArrowRight") jump(5);
    else if (k === "j") jump(-10);
    else if (k === "l") jump(10);
    else if (k === "ArrowUp" || k === "ArrowDown") {
      setVolume((el.muted ? 0 : el.volume) + (k === "ArrowUp" ? 0.1 : -0.1));
      flash(`${Math.round(el.volume * 100)} %`);
    } else if (k === "m") el.muted = !el.muted;
    else if (k === "f" && film) void wide();
    else if (k === "c" && words) captions();
    else if (k === "Home") go(0);
    else if (k === "End") go(length());
    else if (/^[0-9]$/.test(k)) go((length() * Number(k)) / 10);
    else if (k === "<" || k === ">") {
      const i = SPEEDS.indexOf(el.playbackRate) + (k === ">" ? 1 : -1);
      if (SPEEDS[i]) setSpeed(SPEEDS[i]), flash(`${SPEEDS[i]}×`);
    } else return;
    e.preventDefault();
    wake();
  });

  // Keys on a keyboard, headphones and the lock screen.
  const session = navigator.mediaSession;
  const act = (name: MediaSessionAction, f: (() => void) | null) => {
    try {
      session?.setActionHandler(name, f);
    } catch {
      // Not known here.
    }
  };
  const announce = (t: string, artist?: string, src?: string) => {
    if (session && "MediaMetadata" in window) session.metadata = new MediaMetadata({ title: t, artist: artist ?? "", artwork: src ? [{ src }] : [] });
  };
  announce(o.name);
  act("play", start);
  act("pause", () => el.pause());
  act("seekbackward", () => jump(-10));
  act("seekforward", () => jump(10));
  act("previoustrack", o.prev ?? null);
  act("nexttrack", o.next ?? null);

  // ── Beginning and end ─────────────────────────────────────────────────────

  const v = Number(keep.get("volume") || 1);
  el.volume = v >= 0 && v <= 1 ? v : 1;
  el.muted = keep.get("muted") === "1";
  setSpeed(SPEEDS.find((s) => s === Number(keep.get("speed"))) ?? 1);

  const begin = () => {
    const before = places()[o.id]?.[0] ?? 0;
    const time = o.from?.time ?? (before > 15 && before < length() * 0.95 ? before : 0);
    if (time && time < length()) el.currentTime = time;
    if (o.from?.playing) start();
    paint();
  };
  if (el.readyState >= 1) begin();
  else on(el, "loadedmetadata", begin, { once: true });
  let saved = 0;
  on(el, "timeupdate", () => {
    if (length() < 120 || Math.abs(el.currentTime - saved) < 5) return;
    saved = el.currentTime;
    remember(o.id, saved);
  });
  paint();
  wake();

  return {
    root,
    tags(t, artist, src) {
      if (t) title.textContent = t;
      by.textContent = artist ?? "";
      if (src) {
        art.replaceChildren(h("img", { src, alt: "" }));
        shade.style.backgroundImage = `url("${src}")`;
      }
      announce(t ?? o.name, artist, src);
    },
    stop() {
      closeMenu?.();
      end.abort();
      cancelAnimationFrame(frame);
      [rest, late, soon].forEach(clearTimeout);
      page.classList.remove("idle");
      if (words_url) URL.revokeObjectURL(words_url);
      if (document.pictureInPictureElement === el) void document.exitPictureInPicture().catch(() => {});
      (["play", "pause", "seekbackward", "seekforward", "previoustrack", "nexttrack"] as const).forEach((a) => act(a, null));
    },
  };
}

/** SRT, the usual form of subtitles, in the form that browsers know. */
export function toVtt(raw: string): string {
  const text = raw.replace(/^\ufeff/, "").replace(/\r\n?/g, "\n");
  if (text.startsWith("WEBVTT")) return text;
  return `WEBVTT\n\n${text.replace(/(\d{1,2}:\d{2}:\d{2}),(\d{1,3})/g, "$1.$2")}`;
}
