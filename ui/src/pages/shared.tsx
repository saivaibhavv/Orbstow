import { Copy, Ellipsis, ExternalLink, File, Folder, FolderOpen, Link2, Link2Off, Plus, Settings2, Trash2 } from "lucide-react";
import { useCallback, useRef, useState } from "react";
import { cn, focusRing } from "@/knowns/lib/utils";
import { Alert } from "@/knowns/ui/alert";
import { Badge } from "@/knowns/ui/badge";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Empty } from "@/knowns/ui/empty";
import { Menu } from "@/knowns/ui/menu";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { PageHeader, useAction, useConfirm } from "@/components/common";
import { FileIcon } from "@/components/media-tiles";
import { ended, LinkDialog, settingsOf, ShareDialog, useCopy, Watching } from "@/components/share-panel";
import { MyAddress } from "@/components/address";
import { TurnOnSharing } from "@/components/sharing-setup";
import { api, messageOf } from "@/lib/api";
import { ago, bytes, count, dateTime, parentOf, plural } from "@/lib/format";
import { useFresh } from "@/lib/fresh";
import { lastFolder, settingsStart, useNav } from "@/lib/nav";
import { useSnap } from "@/lib/store";
import type { SharedLink, ShareTarget } from "@/lib/types";

const EVERY = 5_000;

function State({ link }: { link: SharedLink }) {
  const job = useSnap((s) => s.sharing.jobs.find((j) => j.token === link.token));
  const end = ended(link);
  if (!link.open) return <Badge tone="neutral">Off</Badge>;
  if (end) return <Badge tone="warning">{end}</Badge>;
  if (link.problem) return <Badge tone="danger">Problem</Badge>;
  if (job?.total_bytes) return <Badge tone="info">{Math.floor((job.done_bytes / job.total_bytes) * 100)} %</Badge>;
  if (job || link.waiting > 0) return <Badge tone="info">Getting ready</Badge>;
  return null;
}

export function SharedPage() {
  const ready = useSnap((s) => s.sharing.ready);
  const jobs = useSnap((s) => s.sharing.jobs.length);
  const url = useSnap((s) => s.sharing.url);
  const trouble = useSnap((s) => s.sharing.trouble);
  const drives = useSnap((s) => s.config.drives);
  const [links, setLinks] = useState<SharedLink[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<SharedLink | null>(null);
  const [chosen, setChosen] = useState<ShareTarget | null>(null);
  const asked = useRef(0);
  const { busy, run } = useAction();
  const { go } = useNav();
  const ask = useConfirm();
  const copy = useCopy();

  const load = useCallback(async (late: () => boolean = () => false) => {
    const turn = ++asked.current;
    try {
      const l = await api.sharedLinks();
      if (late() || turn !== asked.current) return;
      setLinks(l);
      setError(null);
    } catch (e) {
      if (!late() && turn === asked.current) setError(messageOf(e));
    }
  }, []);
  useFresh(load, EVERY, `${ready} ${jobs} ${url}`);

  const put = (l: SharedLink) => {
    asked.current++;
    setLinks((all) => all && all.map((x) => (x.token === l.token ? l : x)));
    setEditing((e) => (e?.token === l.token ? l : e));
  };
  const remove = async (l: SharedLink) => {
    const ok = await ask({
      title: `Delete the link to “${l.name}”?`,
      description: "The link stops working for good. Your file is not touched.",
      confirm: "Delete link",
      danger: true,
    });
    if (!ok) return;
    await run(l.token, () => api.removeLink(l.token), "The link is deleted");
    void load();
  };
  const act = (what: string, l: SharedLink) => {
    if (what === "copy") void copy(l.url);
    if (what === "open") void run(l.token, () => api.openUrl(l.url));
    if (what === "settings") setEditing(l);
    if (what === "switch") void run(l.token, () => api.changeLink(l.token, { ...settingsOf(l), open: !l.open })).then((n) => n && put(n));
    if (what === "delete") void remove(l);
    if (what === "folder" && l.drive_id) {
      lastFolder.set(l.drive_id, parentOf(l.path));
      void run(l.token, () => api.selectDrive(l.drive_id!)).then(() => go("files"));
    }
  };

  const share = async (folders: boolean) => {
    const target = await run("pick", async () => {
      const [path] = await api.pickPaths(folders);
      return path ? api.locate(path) : null;
    });
    if (target) setChosen(target);
  };
  const add = (
    <Menu
      aria-label="Share something from this PC"
      align="end"
      width={190}
      trigger={
        <Button size="md" icon={<Plus />} loading={busy === "pick"}>
          Share
        </Button>
      }
      items={[
        { id: "file", label: "A file", icon: <File /> },
        { id: "folder", label: "A folder", icon: <Folder /> },
      ]}
      onSelect={(i) => void share(i.id === "folder")}
    />
  );

  const opens = links?.reduce((n, l) => n + l.opens, 0) ?? 0;
  const local =
    chosen ??
    (editing?.here
      ? { drive_id: "", path: editing.path }
      : editing?.drive_id && !editing.deleted
        ? { drive_id: editing.drive_id, path: editing.path }
        : null);
  return (
    <>
      <PageHeader title="Shared" description={links?.length ? `${plural(links.length, "link")} · ${plural(opens, "visit")}` : "Files and folders that others can open with a link"} actions={ready && links && add} />
      {(error ?? trouble) && (
        <div className="mb-4">
          <Alert tone="danger">{error ?? trouble}</Alert>
        </div>
      )}
      {ready && (
        <MyAddress
          onSettings={() => {
            settingsStart.tab = "sharing";
            go("settings");
          }}
        />
      )}
      {!ready && !(links === null && !error) ? (
        <Card className="mx-auto max-w-[520px] px-5 py-5">
          <TurnOnSharing />
        </Card>
      ) : (
        <Card className="overflow-hidden">
          {!links ? (
            !error && (
              <div className="p-4">
                <SkeletonList rows={4} label="Loading links" />
              </div>
            )
          ) : links.length === 0 ? (
            <Empty
              size="md"
              icon={<Link2 />}
              title="Nothing is shared"
              description="Right-click any file in Explorer and choose “Share with Orbstow”, or choose one here."
              actions={add}
            />
          ) : (
            <ul aria-label="Links">
              {links.map((l) => {
                const drive = drives.find((d) => d.id === l.drive_id);
                const details = [
                  // A closed link has no copies, so it does not know.
                  l.files > 0 && (l.kind === "folder" ? plural(l.files, "file") : bytes(l.size)),
                  l.pc !== null ? (l.here ? "This PC" : l.pc) : drive ? drive.label : "on another PC",
                  l.has_password && "password",
                  l.view_only && "view only",
                  l.expires !== null && l.expires > Date.now() && `ends ${dateTime(l.expires)}`,
                ];
                return (
                  <li key={l.token} className="flex items-center border-b pr-2 transition-colors last:border-b-0 hover:bg-muted/40">
                    <button
                      type="button"
                      onClick={() => setEditing(l)}
                      className={cn("flex min-w-0 flex-1 items-center gap-3 py-2.5 pl-4 text-left", focusRing, "-outline-offset-2!")}
                    >
                      <FileIcon name={l.name} dir={l.kind === "folder"} />
                      <span className="min-w-0 flex-1">
                        <span className="flex items-center gap-2">
                          <span className="truncate text-[13.5px] font-medium">{l.name}</span>
                          <State link={l} />
                        </span>
                        <span className="block truncate text-[12px] text-muted-foreground tabular-nums">{details.filter(Boolean).join(" · ")}</span>
                        <span className="block truncate text-[12px] text-muted-foreground tabular-nums sm:hidden">
                          {`${plural(l.opens, "visit")} · ${plural(l.downloads, "download")}`}
                        </span>
                      </span>
                      <span className="w-[170px] text-right text-[12.5px] tabular-nums max-sm:hidden">
                        <span className="block">{`${plural(l.opens, "visit")} · ${l.max_downloads ? `${count(l.downloads)} of ${l.max_downloads} downloads` : plural(l.downloads, "download")}`}</span>
                        <span className="block text-[12px] text-muted-foreground">{l.watching ? <Watching link={l} /> : l.last_opened ? `Opened ${ago(l.last_opened)}` : "Not opened yet"}</span>
                      </span>
                    </button>
                    <Button size="sm" variant="ghost" icon={<Copy />} aria-label={`Copy the link to ${l.name}`} title="Copy link" disabled={!l.open} onClick={() => act("copy", l)} />
                    <Menu
                      aria-label={`Actions for the link to ${l.name}`}
                      align="end"
                      width={210}
                      trigger={<Button variant="ghost" size="sm" icon={<Ellipsis />} loading={busy === l.token} aria-label={`Actions for the link to ${l.name}`} />}
                      items={[
                        { id: "open", label: "Open the link", icon: <ExternalLink />, disabled: !l.open },
                        { id: "settings", label: "Settings", icon: <Settings2 /> },
                        ...(drive && !l.deleted ? [{ id: "folder", label: "Show in Files", icon: <FolderOpen /> }] : []),
                        { id: "switch", label: l.open ? "Switch off" : "Switch on", icon: l.open ? <Link2Off /> : <Link2 /> },
                        { id: "delete", label: "Delete link", icon: <Trash2 />, danger: true },
                      ]}
                      onSelect={(i) => act(i.id, l)}
                    />
                  </li>
                );
              })}
            </ul>
          )}
        </Card>
      )}
      <ShareDialog
        target={local}
        link={chosen ? null : editing}
        onChange={(l) => {
          put(l);
          setEditing(l);
        }}
        onClose={() => {
          setEditing(null);
          setChosen(null);
          void load();
        }}
      />
      <LinkDialog link={editing && !local ? editing : null} onClose={() => setEditing(null)} onChange={put} />
    </>
  );
}
