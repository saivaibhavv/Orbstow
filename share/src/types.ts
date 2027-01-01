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
}

/** What a visitor's browser gets to know. */
export type Shown =
  | { state: "gone" }
  | { state: "expired" }
  | { state: "used-up" }
  | { state: "soon"; name: string }
  | { state: "password"; wrong?: boolean; wait?: number }
  | {
      state: "open";
      kind: "file" | "folder";
      name: string;
      viewOnly: boolean;
      /** Each download counts, so nothing is shown before. */
      limited: boolean;
      expires: number | null;
      items: { path: string; size: number; mtime: number; type: string; playable: boolean }[];
    };
