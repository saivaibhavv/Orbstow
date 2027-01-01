import { createContext, useContext } from "react";

export const PAGES = ["drives", "files", "activity", "shared", "chats", "settings"] as const;
export type Page = (typeof PAGES)[number];

export interface Nav {
  page: Page;
  go: (page: Page) => void;
  newDrive: (restore?: boolean) => void;
  editDrive: (id: string) => void;
  addAccount: () => void;
  installTools: () => void;
  installing: boolean;
}

export const NavCtx = createContext<Nav | null>(null);
export const useNav = () => useContext(NavCtx)!;

/** The tab that the settings open with, when another page leads there. */
export const settingsStart: { tab: "general" | "sharing" } = { tab: "general" };

/** Where the file list was, per drive, so that coming back to the page continues there. */
export const lastFolder = new Map<string, string>();
