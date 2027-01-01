import { DownloadCloud, Search } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Alert } from "@/knowns/ui/alert";
import { Button } from "@/knowns/ui/button";
import { Card } from "@/knowns/ui/card";
import { Empty } from "@/knowns/ui/empty";
import { Input } from "@/knowns/ui/input";
import { SkeletonList } from "@/knowns/ui/skeleton";
import { Switch } from "@/knowns/ui/switch";
import { PageHeader, useAction } from "@/components/common";
import { DrivePicker, NoDrive } from "@/components/drive-picker";
import { Beam } from "@/components/effects";
import { api, messageOf } from "@/lib/api";
import { ago, plural } from "@/lib/format";
import { useActiveId, useSnap } from "@/lib/store";
import type { ChatRef, Dialog } from "@/lib/types";

/** The same key as `ChatRef::key` in crates/td-core/src/index.rs. */
const keyOf = (c: ChatRef) =>
  c.type === "selfchat" ? (c.account ? `self@${c.account}` : "self") : `${{ channel: "c", chat: "g", user: "u" }[c.type]}${c.id}`;

const TYPE = { selfchat: "Your own notes", channel: "Channel", chat: "Group", user: "Person" };

export function ChatsPage() {
  const id = useActiveId();
  if (!id) return <NoDrive title="Chats" />;
  return <Chats key={id} id={id} />;
}

function Chats({ id }: { id: string }) {
  const synced = useSnap((s) => s.sync_chats);
  const [chats, setChats] = useState<Dialog[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [typing, setTyping] = useState(false);
  const { busy, run } = useAction();

  const load = useCallback(() => {
    setError(null);
    api.listDialogs(id).then(setChats, (e) => setError(messageOf(e)));
  }, [id]);
  useEffect(load, [load]);

  const imported = new Set(synced.map((s) => keyOf(s.chat)));
  const term = query.trim().toLowerCase();
  const others = chats?.filter((c) => !imported.has(keyOf(c.chat)) && c.title.toLowerCase().includes(term));

  return (
    <>
      <PageHeader
        title="Chats"
        description="Show the files of a chat on the drive. They stay in the chat and take up no space on this PC."
        actions={<DrivePicker />}
      />
      <div className="grid grid-cols-[minmax(0,1fr)] gap-5">
        {synced.length > 0 && (
          <Card className="overflow-hidden">
            <h2 className="px-5 pt-4 pb-3 text-[14.5px] font-semibold tracking-tight">On this drive</h2>
            <ul>
              {synced.map((s) => {
                const key = keyOf(s.chat);
                return (
                  <li key={key} className="flex items-center gap-3 border-t px-5 py-3">
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13.5px] font-medium">{s.title}</div>
                      <div className="truncate text-[12.5px] text-muted-foreground tabular-nums">
                        {plural(s.imported_count, "file")} · checked {ago(s.synced_at)}
                      </div>
                    </div>
                    <span className="text-[12.5px] text-muted-foreground max-[440px]:hidden">Add new files</span>
                    <Switch
                      tone="emerald"
                      checked={s.enabled}
                      disabled={busy === key}
                      onCheckedChange={(on) => void run(key, () => api.setChatSync(id, key, on))}
                      aria-label={`Add new files from ${s.title}`}
                    />
                  </li>
                );
              })}
            </ul>
          </Card>
        )}

        <Card className="overflow-hidden">
          <div className="p-4">
            <Beam line active={typing} color="ocean" className="rounded-[10px]">
              <Input
                size="lg"
                type="search"
                icon={<Search />}
                aria-label="Search chats"
                placeholder="Search chats"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onFocus={() => setTyping(true)}
                onBlur={() => setTyping(false)}
              />
            </Beam>
          </div>
          {error ? (
            <div className="px-4 pb-4">
              <Alert tone="danger" action={{ label: "Try again", onClick: load }}>
                {error}
              </Alert>
            </div>
          ) : !others ? (
            <div className="px-4 pb-4">
              <SkeletonList rows={5} label="Loading chats" />
            </div>
          ) : others.length === 0 ? (
            <Empty size="sm" title={term ? "No chat has this name" : synced.length ? "No more chats" : "This account has no chats"} />
          ) : (
            <ul className="max-h-[520px] overflow-y-auto">
              {others.map((c) => {
                const key = keyOf(c.chat);
                return (
                  <li key={key} className="flex items-center gap-3 border-t px-5 py-2.5">
                    <span
                      aria-hidden="true"
                      className="grid size-8 flex-none place-items-center rounded-full bg-muted text-[13px] font-medium text-muted-foreground"
                    >
                      {[...c.title][0]?.toUpperCase()}
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13.5px] font-medium">{c.title}</div>
                      <div className="truncate text-[12.5px] text-muted-foreground">{TYPE[c.chat.type]}</div>
                    </div>
                    <Button
                      size="sm"
                      variant="secondary"
                      icon={<DownloadCloud />}
                      loading={busy === key}
                      disabled={busy !== null && busy !== key}
                      onClick={() =>
                        void run(key, () => api.importChat(id, c.chat, c.title), (n) =>
                          n ? `${plural(n, "file")} from “${c.title}” added` : `“${c.title}” has no files yet`,
                        )
                      }
                    >
                      Add files
                    </Button>
                  </li>
                );
              })}
            </ul>
          )}
        </Card>
      </div>
    </>
  );
}
