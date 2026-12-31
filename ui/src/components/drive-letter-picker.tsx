import { useState } from "react";
import { cn, focusRing } from "../lib/utils";
import { Input } from "./ui/controls";

const ALL_LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("");

/**
 * Lets the user pick ANY free drive letter (or type a custom single letter A-Z).
 * Only letters already occupied by Windows (`systemUsed`) or another TelegramDrive
 * drive (`assignedLetters`) are blocked.
 */
export function DriveLetterPicker({
  value,
  onChange,
  systemUsed,
  assignedLetters,
  label = "Drive letter",
}: {
  value: string;
  onChange: (letter: string) => void;
  systemUsed: string[];
  assignedLetters: string[];
  label?: string;
}) {
  const [custom, setCustom] = useState(value);
  const [error, setError] = useState<string | null>(null);

  const sysSet = new Set(systemUsed.map((l) => l.toUpperCase()));
  const usedSet = new Set(
    assignedLetters.map((l) => l.toUpperCase()).filter((l) => l !== value.toUpperCase())
  );

  const trySelect = (raw: string) => {
    const ch = raw.replace(/[^a-zA-Z]/g, "").toUpperCase().slice(-1);
    setCustom(ch);
    if (!ch) {
      setError("Enter a single letter (A–Z).");
      return;
    }
    if (sysSet.has(ch)) {
      setError(`${ch}: is already in use by Windows.`);
      return;
    }
    if (usedSet.has(ch)) {
      setError(`${ch}: is already assigned to another TelegramDrive drive.`);
      return;
    }
    setError(null);
    onChange(ch);
  };

  return (
    <div className="space-y-2.5">
      <div className="flex items-center justify-between gap-3">
        <span className="text-[13px] font-medium text-foreground">{label}</span>
        <div className="flex items-center gap-2">
          <span className="text-[11.5px] text-muted-foreground">Custom:</span>
          <Input
            value={custom}
            maxLength={2}
            aria-label="Custom drive letter"
            onChange={(e) => trySelect(e.target.value)}
            className="h-7 w-14 rounded-[8px] px-2 text-center font-mono text-[12.5px] font-semibold uppercase"
            placeholder="Z"
          />
        </div>
      </div>

      {error && (
        <p role="alert" className="text-[12px] text-red-600 dark:text-red-400">
          {error}
        </p>
      )}

      <div role="radiogroup" aria-label={label} className="flex flex-wrap gap-1.5">
        {ALL_LETTERS.slice(3).map((letter) => {
          const isSys = sysSet.has(letter);
          const isAssigned = usedSet.has(letter);
          const blocked = isSys || isAssigned;
          const active = value.toUpperCase() === letter;
          return (
            <button
              key={letter}
              type="button"
              role="radio"
              aria-checked={active}
              disabled={blocked}
              title={
                isSys
                  ? `${letter}: is in use by Windows`
                  : isAssigned
                    ? `${letter}: is assigned to another TelegramDrive drive`
                    : `Use ${letter}:`
              }
              onClick={() => {
                setCustom(letter);
                setError(null);
                onChange(letter);
              }}
              className={cn(
                "inline-flex h-8 min-w-[36px] items-center justify-center rounded-[8px] border px-2 font-mono text-[12px] font-medium transition-colors duration-(--kn-dur-fast)",
                blocked
                  ? "cursor-not-allowed border-border/50 bg-muted/40 text-muted-foreground/40 line-through"
                  : active
                    ? "cursor-pointer border-primary bg-primary text-primary-foreground"
                    : "cursor-pointer border-border bg-field/60 text-muted-foreground hover:bg-field hover:text-foreground",
                focusRing
              )}
            >
              {letter}:
            </button>
          );
        })}
      </div>
      <p className="text-[11.5px] text-muted-foreground">
        Struck-through letters are already used by Windows ({systemUsed.join(":, ") || "none"}:) or another drive.
      </p>
    </div>
  );
}
