// Questions and menus of the page with all files.
import { h, icon, type Icon } from "./dom";

export interface Choice<T> {
  label: string;
  value: T;
  main?: boolean;
  danger?: boolean;
}

/** Shows something over the page. Resolves with what was chosen, or `null` when it was closed. */
export function dialog<T>(title: string, content: (Node | null)[], choices: Choice<T>[], check?: () => T | null | undefined): Promise<T | null> {
  return new Promise((done) => {
    const before = document.activeElement as HTMLElement | null;
    let result: T | null = null;
    const end = (v: T | null) => {
      result = v;
      box.close();
    };
    const buttons = choices.map((c) =>
      h("button", { type: c.main ? "submit" : "button", class: `button${c.main ? " main" : ""}${c.danger ? " danger" : ""}`, onclick: c.main && check ? undefined : () => end(c.value) }, c.label),
    );
    const form = h("form", { method: "dialog", class: "ask" }, h("h2", {}, title), ...content, h("div", { class: "choices" }, ...buttons));
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const v = check?.();
      if (v !== undefined && v !== null) end(v);
    });
    const box = h("dialog", { "aria-label": title }, form);
    box.addEventListener("close", () => {
      box.remove();
      if (before?.isConnected) before.focus({ preventScroll: true });
      done(result);
    });
    // A click beside it closes it.
    box.addEventListener("pointerdown", (e) => e.target === box && box.close());
    document.body.append(box);
    box.showModal();
    (box.querySelector<HTMLElement>("input, [data-first]") ?? buttons.find((b) => b.classList.contains("main")))?.focus();
  });
}

/** Asks for a name. `stem`: how much of it is selected, so the type stays when typing. */
export function askName(title: string, label: string, name: string, stem: number, refuse: (name: string) => string | null): Promise<string | null> {
  const field = h("input", { type: "text", value: name, "aria-label": "Name", autocomplete: "off", spellcheck: "false", maxlength: 240 });
  const error = h("p", { class: "error", role: "alert" });
  const p = dialog<string>(title, [field, error], [{ label: "Cancel", value: null as unknown as string }, { label, value: "", main: true }], () => {
    const wish = field.value.trim();
    const why = refuse(wish);
    error.textContent = why ?? "";
    return why === null ? wish : null;
  });
  field.setSelectionRange(0, stem);
  return p;
}

export interface Action {
  label: string;
  icon: Icon;
  keys?: string;
  danger?: boolean;
  /** A line above it. */
  apart?: boolean;
  run: () => void;
}

let open: (() => void) | null = null;
export const closeMenu = () => open?.();

export function menu(at: { x: number; y: number }, actions: Action[], from?: HTMLElement) {
  closeMenu();
  const before = from ?? (document.activeElement as HTMLElement | null);
  const items = actions.map((a) =>
    h("button", { type: "button", role: "menuitem", tabindex: -1, class: a.danger ? "danger" : a.apart ? "apart" : undefined, onclick: () => (close(), a.run()) }, icon(a.icon), h("span", {}, a.label), a.keys ? h("kbd", {}, a.keys) : null),
  );
  const box = h("div", { class: "popup", role: "menu" }, ...items);
  const away = (e: Event) => !box.contains(e.target as Node) && close();
  const close = () => {
    if (open !== close) return;
    open = null;
    const had = box.contains(document.activeElement);
    box.remove();
    for (const t of ["pointerdown", "wheel", "contextmenu"]) document.removeEventListener(t, away, true);
    removeEventListener("blur", close);
    removeEventListener("resize", close);
    if (had && before?.isConnected) before.focus({ preventScroll: true });
  };
  box.addEventListener("keydown", (e) => {
    const i = items.indexOf(document.activeElement as HTMLButtonElement);
    const to = e.key === "ArrowDown" ? i + 1 : e.key === "ArrowUp" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? -1 : null;
    e.stopPropagation();
    if (e.key === "Escape" || e.key === "Tab") (e.preventDefault(), close());
    else if (to !== null) (e.preventDefault(), items.at(to % items.length)?.focus());
  });
  box.addEventListener("contextmenu", (e) => e.preventDefault());
  document.body.append(box);
  const { width, height } = box.getBoundingClientRect();
  box.style.left = `${Math.max(8, Math.min(at.x, innerWidth - width - 8))}px`;
  box.style.top = `${Math.max(8, at.y + height > innerHeight - 8 ? Math.min(at.y - height, innerHeight - height - 8) : at.y)}px`;
  open = close;
  for (const t of ["pointerdown", "wheel", "contextmenu"]) document.addEventListener(t, away, true);
  addEventListener("blur", close);
  addEventListener("resize", close);
  items[0]?.focus({ preventScroll: true });
}

/** Opens a menu below a button. */
export const menuBelow = (b: HTMLElement, actions: Action[]) => {
  const r = b.getBoundingClientRect();
  menu({ x: r.left, y: r.bottom + 6 }, actions, b);
};
