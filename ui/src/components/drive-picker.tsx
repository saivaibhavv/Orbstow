import { Plus } from "lucide-react";
import { Button } from "@/knowns/ui/button";
import { Empty } from "@/knowns/ui/empty";
import { Select } from "@/knowns/ui/select";
import { api } from "@/lib/api";
import { useNav } from "@/lib/nav";
import { refresh, useActiveId, useSnap } from "@/lib/store";
import { PageHeader } from "./common";

/** Chooses the drive a page is about. Hidden while there is only one. */
export function DrivePicker() {
  const drives = useSnap((s) => s.config.drives.map((d) => ({ value: d.id, label: `${d.label} (${d.letter}:)` })));
  const active = useActiveId();
  if (drives.length < 2) return null;
  return (
    <Select className="w-[200px] max-sm:w-full" aria-label="Drive" value={active} options={drives} onChange={(e) => void api.selectDrive(e.target.value).then(refresh)} />
  );
}

/** A page that needs a drive, before there is one. */
export function NoDrive({ title }: { title: string }) {
  const { newDrive } = useNav();
  return (
    <>
      <PageHeader title={title} />
      <Empty
        bordered
        size="lg"
        title="No drives yet"
        description="Create a drive first. Then its files appear here."
        actions={
          <Button icon={<Plus />} onClick={() => newDrive()}>
            Create a drive
          </Button>
        }
      />
    </>
  );
}
