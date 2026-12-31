// Orbstow site: header, menu, reveal, accordion, app pages, the drive preview, recommended download.
(() => {
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];
  const root = document.documentElement;

  // Motion follows the OS setting; ?motion=off / ?motion=on overrides it for testing.
  const reduced = () =>
    root.classList.contains("motion-off") ||
    (!root.classList.contains("motion-on") && matchMedia("(prefers-reduced-motion: reduce)").matches);

  // ---------- Header and mobile menu ----------
  const nav = $(".nav");
  const onScroll = () => nav.classList.toggle("scrolled", window.scrollY > 8);
  onScroll();
  window.addEventListener("scroll", onScroll, { passive: true });

  const menu = $(".menu-btn");
  const links = $(".nav-links");
  const narrow = matchMedia("(max-width: 860px)");
  // a closed phone menu leaves the tab order at once, while it is still fading out
  const syncMenu = () => { links.inert = narrow.matches && !nav.classList.contains("open"); };
  const setMenu = (open) => {
    nav.classList.toggle("open", open);
    menu.setAttribute("aria-expanded", String(open));
    syncMenu();
  };
  narrow.addEventListener("change", syncMenu);
  syncMenu();
  menu.addEventListener("click", () => setMenu(!nav.classList.contains("open")));
  $$(".nav-links a").forEach((a) => a.addEventListener("click", () => setMenu(false)));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && nav.classList.contains("open")) { setMenu(false); menu.focus(); }
  });
  document.addEventListener("pointerdown", (e) => {
    if (nav.classList.contains("open") && !nav.contains(e.target)) setMenu(false);
  });

  // ---------- Reveal on scroll (stagger of 55 ms, the whole spread within 240 ms) ----------
  const reveal = $$(".reveal");
  if ("IntersectionObserver" in window) {
    const io = new IntersectionObserver((entries) => {
      entries.filter((e) => e.isIntersecting).forEach((e, i) => {
        e.target.style.setProperty("--delay", `${Math.min(i * 55, 220)}ms`);
        e.target.classList.add("in");
        io.unobserve(e.target);
      });
    }, { rootMargin: "0px 0px -6% 0px", threshold: 0.05 });
    reveal.forEach((el) => io.observe(el));
  } else {
    reveal.forEach((el) => el.classList.add("in"));
  }

  // ---------- Accordion: glide open, quick close, and it can turn around mid-way ----------
  const css = getComputedStyle(root);
  const token = (name) => css.getPropertyValue(name).trim();
  $$("details.acc").forEach((d) => {
    const summary = $("summary", d);
    const body = $(".acc-body", d);
    let anim = null;
    summary.addEventListener("click", (e) => {
      if (reduced() || !body.animate) {                     // the browser's own instant toggle
        anim?.cancel();                                     // settle anything still moving first
        anim = null;
        if (d.classList.contains("closing")) { d.classList.remove("closing"); d.open = false; }
        return;
      }
      e.preventDefault();
      const opening = !d.open || d.classList.contains("closing");
      const from = d.open ? body.getBoundingClientRect().height : 0;
      anim?.cancel();
      d.open = true;
      d.classList.toggle("closing", !opening);
      const to = opening ? body.scrollHeight : 0;
      const run = (easing) => body.animate(
        [{ height: `${from}px`, opacity: opening ? 0.4 : 1 }, { height: `${to}px`, opacity: opening ? 1 : 0 }],
        { duration: opening ? 410 : 120, easing, fill: opening ? "none" : "forwards" });
      try { anim = run(token(opening ? "--ease-glide" : "--ease-out")); }
      catch { anim = run("ease-out"); }                     // no linear() easing in this browser
      anim.onfinish = () => {
        if (!opening) { d.open = false; d.classList.remove("closing"); }
        anim.cancel();
        anim = null;
      };
    });
  });

  // ---------- Pages of the app ----------
  const tablist = $('[role="tablist"]');
  const tabs = $$('[role="tab"]', tablist);
  const select = (i, focus) => {
    tabs.forEach((t, k) => {
      const on = k === i;
      const panel = document.getElementById(t.getAttribute("aria-controls"));
      const was = !panel.hidden;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
      panel.hidden = !on;
      panel.classList.toggle("entering", on && !was);
    });
    tablist.style.setProperty("--tab", i);
    if (focus) tabs[i].focus();
  };
  tabs.forEach((t, i) => {
    t.addEventListener("click", () => select(i));
    t.addEventListener("keydown", (e) => {
      const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
      if (next === undefined) return;
      e.preventDefault();
      select((next + tabs.length) % tabs.length, true);
    });
  });

  // ---------- The drive preview (sample files, nothing is sent) ----------
  const list = $("#demo-files");
  const add = $("#demo-add");
  const say = $("#demo-status");
  const files = [
    ["Birthday party.mp4", "1.4 GB", "film"], ["House contract.pdf", "2.4 MB", "file-text"],
    ["Holiday 2026.zip", "3.2 GB", "archive"], ["Beach at sunset.jpg", "5.1 MB", "image"],
    ["Evening mix.flac", "38 MB", "music"],
  ];
  const start = [["First snow.jpg", "4.2 MB", "image"], ["Budget 2027.xlsx", "310 KB", "file-text"], ["Road trip.mp4", "860 MB", "film"]];
  const icon = (name) => `<svg class="i" aria-hidden="true"><use href="assets/icons.svg#${name}"/></svg>`;
  let total = start.length;
  let next = 0;
  let busy = false;
  const row = ([name, size, kind], done) => {
    const li = document.createElement("li");
    li.innerHTML = `<span class="kind">${icon(kind)}</span><div><b>${name}</b><small>${size} · <span class="state"></span></small><span class="bar"><i></i></span></div><span class="done">${icon("check")}</span>`;
    const state = (text, stage) => { $(".state", li).textContent = text; li.dataset.stage = stage; };
    if (done) state("In Telegram", "done");
    return { li, state, bar: $(".bar i", li) };
  };
  start.forEach((f) => list.append(row(f, true).li));

  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const save = async () => {
    if (busy) return;
    busy = true;
    add.setAttribute("aria-disabled", "true");
    const file = files[next++ % files.length];
    const r = row(file, false);
    r.li.classList.add("new");
    r.state("Saved on your disk", "saved");
    list.prepend(r.li);
    if (list.children.length > 3) list.lastElementChild.remove();
    $("#demo-count").textContent = `${++total} files`;
    say.textContent = `${file[0]} is saved on your disk and is being uploaded.`;
    await wait(900);
    for (let p = 0; p < 100;) {
      p = Math.min(100, p + 4 + Math.random() * 9);
      r.state(`Uploading, ${Math.round(p)}%`, "sending");
      r.bar.style.transform = `scaleX(${p / 100})`;
      await wait(110);
    }
    r.state("In Telegram", "done");
    say.textContent = `${file[0]} is in Telegram.`;
    busy = false;
    add.removeAttribute("aria-disabled");
  };
  add.addEventListener("click", save);
  if (!reduced()) setTimeout(() => { if (!document.hidden) save(); }, 1400);

  // ---------- Highlight the right download for this PC (Chromium exposes the CPU architecture) ----------
  const pick = (arch) => {
    const card = $(`.dl[data-arch="${arch}"]`);
    if (!card) return;
    card.classList.add("recommended");
    $("[data-picked]").hidden = false;
  };
  if (navigator.userAgentData?.getHighEntropyValues) {
    navigator.userAgentData.getHighEntropyValues(["architecture", "bitness"])
      .then((v) => pick(v.architecture === "arm" ? "arm64" : "x64"))
      .catch(() => pick("x64"));
  } else {
    pick(/ARM64|aarch64/i.test(navigator.userAgent) ? "arm64" : "x64");
  }

  $$("[data-year]").forEach((el) => (el.textContent = new Date().getFullYear()));
})();
