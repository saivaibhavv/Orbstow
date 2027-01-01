/** A message with a file: channel and message id. */
export interface Part {
  c: string;
  m: number;
  size: number;
}

/** One shared file. In a folder link `path` is relative to the folder, otherwise it is the name. */
export interface Item {
  path: string;
  size: number;
  mtime: number;
  /** Empty while the app still prepares the file. */
  parts: Part[];
  /** For the app: which version of which file this is a copy of. Not used here. */
  from: string;
  /** The same film in a form that every browser plays. Only for formats that none of them know. */
  playable?: { size: number; parts: Part[] };
}

/** What the app sends to make or change a link. */
export interface LinkInput {
  kind: "file" | "folder";
  name: string;
  open: boolean;
  items: Item[];
  /** Milliseconds since 1970. */
  expires: number | null;
  maxDownloads: number | null;
  viewOnly: boolean;
  /** Left out: stays as it is. `null`: no password. */
  password?: string | null;
  /** For the app: which drive and file this is. Not used here. */
  source: string;
}

/** What the app shows in its list. */
export interface LinkState extends Omit<LinkInput, "items" | "password"> {
  token: string;
  size: number;
  files: number;
  /** Files that are not ready yet. */
  waiting: number;
  hasPassword: boolean;
  created: number;
  opens: number;
  downloads: number;
  lastOpened: number | null;
  /** Opens per day, `2027-01-31` to number, for the last 30 days. */
  days: Record<string, number>;
  /** Pages that show the link right now. */
  watching: number;
}

/** What is known about a visitor's device and place. Cloudflare estimates the place from the address. */
export interface Facts {
  agent: string | null;
  model: string | null;
  system: string | null;
  screen: string | null;
  /** The site that had the link. */
  from: string | null;
  language: string | null;
  country: string | null;
  region: string | null;
  city: string | null;
  zone: string | null;
  network: string | null;
  /** Without its end. */
  ip: string | null;
  /** Cloudflare's data centre. */
  edge: string | null;
  protocol: string | null;
}

/** One visit of a link, for the app. */
export interface Visit extends Facts {
  id: string;
  /** The same browser has the same one on its next visit to this link. */
  device: string;
  at: number;
  last: number;
  /** How long the page was open, in milliseconds. */
  spent: number;
  /** The page is open right now. */
  here: boolean;
  /** An empty path stands for the whole folder as an archive. */
  files: { path: string; opened: number; downloads: number; at: number }[];
}

/** How far the app is with a file that visitors wait for. */
export interface Progress {
  path: string;
  done: number;
  total: number;
}

/** What a visitor's browser gets to know. */
export type Shown =
  | { state: "gone" }
  | { state: "expired" }
  | { state: "used-up" }
  | { state: "soon"; name: string; size: number; type: string; progress: Progress | null }
  | { state: "password"; wrong?: boolean; wait?: number }
  | {
      state: "open";
      /** Names this visit when the page says which file is open. */
      visit: string | null;
      kind: "file" | "folder";
      name: string;
      viewOnly: boolean;
      /** Each download counts, so nothing is shown before. */
      limited: boolean;
      expires: number | null;
      items: { path: string; size: number; mtime: number; type: string; playable: boolean; /** Another one means other content. */ version: string; /** The app is still preparing it. */ ready: boolean }[];
      progress: Progress | null;
    };
