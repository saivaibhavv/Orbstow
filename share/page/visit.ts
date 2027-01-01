// Tells the owner of the link about this visit: the device, and which file is open. Nothing is sent to anyone else.

type Hints = { getHighEntropyValues?: (names: string[]) => Promise<{ model?: string; platform?: string; platformVersion?: string }> };

/** The address that asks for the link, with what only the browser knows about the device. */
export async function about(): Promise<string> {
  const q = new URLSearchParams({ screen: `${Math.round(screen.width * devicePixelRatio)}x${Math.round(screen.height * devicePixelRatio)}` });
  try {
    const hints = (navigator as { userAgentData?: Hints }).userAgentData;
    const slow = new Promise<undefined>((r) => setTimeout(r, 300));
    const known = await Promise.race([hints?.getHighEntropyValues?.(["model", "platformVersion"]), slow]);
    if (known?.model) q.set("model", known.model);
    if (known?.platform) q.set("system", `${known.platform} ${known.platformVersion ?? ""}`.trim());
    const from = document.referrer && new URL(document.referrer).host;
    if (from && from !== location.host) q.set("from", from);
  } catch {
    // Then the owner sees less.
  }
  return `?${q}`;
}
