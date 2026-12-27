import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  amountText,
  groupAmount,
  localDateTime,
  parseAmount,
  tidyAmount,
} from "@/lib/moneySummary";
import { selectClass } from "@/lib/styles";
import type { ManualTx, StoredTransaction, TxDirection } from "@/types/phone";

export interface ManualMoneyDialogProps {
  /** The row added by hand being edited; `null` for a new one. */
  row: StoredTransaction | null;
  /** For a new row: the currency the page shows. */
  currency: string;
  categories: string[];
  /** Both reject with what to tell the user. */
  onSave: (tx: ManualTx) => Promise<void>;
  onDelete: () => Promise<void>;
  onClose: () => void;
}

type Errors = Partial<Record<"amount" | "currency" | "category" | "time", string>>;

const inputClass = `${selectClass} mt-1 aria-invalid:!border-status-danger`;
const buttonClass =
  "btn-tactile rounded-lg border border-ink-700 bg-ink-800 px-3.5 py-2 text-xs font-semibold text-text hover:border-gold-400 hover:text-text-strong cursor-pointer disabled:cursor-default disabled:opacity-60";

/** Add, edit or delete one transaction by hand (SPEC-41). */
export function ManualMoneyDialog({
  row,
  currency,
  categories,
  onSave,
  onDelete,
  onClose,
}: ManualMoneyDialogProps) {
  const [openedMs] = useState(() => row?.timestampMs ?? Date.now());
  const [direction, setDirection] = useState<TxDirection>(row?.direction ?? "out");
  const [amount, setAmount] = useState(
    row ? tidyAmount(amountText(row.amountMinor)) : "",
  );
  const [code, setCode] = useState(row?.currency ?? currency);
  const [category, setCategory] = useState(row ? row.manualCategory || row.category : "");
  const [note, setNote] = useState(row?.note ?? "");
  const [when, setWhen] = useState(() => localDateTime(openedMs));
  const [errors, setErrors] = useState<Errors>({});
  const [failed, setFailed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  const first = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const element = dialog.current!;
    const opener = document.activeElement as HTMLElement | null;
    // jsdom has no `showModal`; the WebView has, and keeps the focus inside.
    if (typeof element.showModal === "function") element.showModal();
    else element.setAttribute("open", "");
    first.current?.focus();
    return () => {
      element.close?.();
      opener?.focus();
    };
  }, []);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setFailed(null);
    try {
      await work();
      onClose();
    } catch (e) {
      setFailed(String(e));
      setBusy(false);
    }
  };

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const amountMinor = parseAmount(amount);
    // Left as it was: the field has no seconds, the stored time does.
    const timestampMs =
      when === localDateTime(openedMs) ? openedMs : new Date(when).getTime();
    const found: Errors = {};
    if (amountMinor === null)
      found.amount = "Enter an amount above zero, like 32000 or 32.50.";
    if (!/^[A-Z]{3}$/.test(code)) found.currency = "Use three letters, like IDR.";
    if (!category.trim()) found.category = "Add a category.";
    if (!Number.isFinite(timestampMs)) found.time = "Enter a date and time.";
    setErrors(found);
    const wrong = Object.keys(found)[0];
    if (wrong) {
      (event.currentTarget.elements.namedItem(wrong) as HTMLElement | null)?.focus();
      return;
    }
    const typed = note.trim();
    void run(() =>
      onSave({
        id: row?.id ?? "",
        direction,
        amountMinor: amountMinor!,
        currency: code,
        category: category.trim(),
        // A note this PC does not know stays as the phone has it.
        note: row && row.note == null && !typed ? null : typed,
        timestampMs,
      }),
    );
  };

  const invalid = (key: keyof Errors) => ({
    name: key,
    "aria-invalid": errors[key] ? true : undefined,
    "aria-describedby": errors[key] ? `manual-money-${key}-error` : undefined,
  });
  const said = (key: keyof Errors) =>
    errors[key] && (
      <p id={`manual-money-${key}-error`} className="mt-1 text-[11px] text-status-danger">
        {errors[key]}
      </p>
    );
  const label = (id: string, text: string) => (
    <label htmlFor={`manual-money-${id}`} className="block text-[11px] text-text-muted">
      {text}
    </label>
  );
  const title = row ? "Edit transaction" : "Add transaction";

  return (
    <dialog
      ref={dialog}
      aria-labelledby="manual-money-title"
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) onClose();
      }}
      // The WebView may close it on a second Escape whatever `cancel` said.
      onClose={(e) => {
        if (!e.currentTarget.open) onClose();
      }}
      className="m-auto w-[min(92vw,22rem)] rounded-xl border border-ink-700 bg-ink-900 p-4 text-text backdrop:bg-ink-950/80"
    >
      <form noValidate onSubmit={submit} className="space-y-3">
        <h2 id="manual-money-title" className="text-sm font-semibold text-text-strong">
          {title}
        </h2>
        <div role="group" aria-label="Direction" className="grid grid-cols-2 gap-1.5">
          {(["out", "in"] as const).map((d) => (
            <button
              key={d}
              type="button"
              aria-pressed={direction === d}
              onClick={() => setDirection(d)}
              className={`${buttonClass} ${direction === d ? "!border-gold-400 !text-gold-400" : ""}`}
            >
              {d === "out" ? "Out" : "In"}
            </button>
          ))}
        </div>
        <div className="grid grid-cols-[1fr_5rem] gap-2">
          <div>
            {label("amount", "Amount")}
            <input
              ref={first}
              id="manual-money-amount"
              inputMode="decimal"
              autoComplete="off"
              value={amount}
              onChange={(e) => {
                const field = e.target;
                const next = groupAmount(
                  amount,
                  field.value,
                  field.selectionStart ?? field.value.length,
                  (e.nativeEvent as InputEvent).inputType === "deleteContentForward",
                );
                // Written here: React would leave the cursor at the end.
                if (field.value !== next.text) {
                  field.value = next.text;
                  field.setSelectionRange(next.cursor, next.cursor);
                }
                setAmount(next.text);
              }}
              onBlur={() => setAmount(tidyAmount(amount))}
              className={inputClass}
              {...invalid("amount")}
            />
          </div>
          <div>
            {label("currency", "Currency")}
            <input
              id="manual-money-currency"
              maxLength={3}
              autoComplete="off"
              value={code}
              onChange={(e) => setCode(e.target.value.toUpperCase())}
              className={inputClass}
              {...invalid("currency")}
            />
          </div>
        </div>
        {said("amount")}
        {said("currency")}
        <div>
          {label("category", "Category")}
          <input
            id="manual-money-category"
            list="manual-money-categories"
            maxLength={64}
            autoComplete="off"
            value={category}
            onChange={(e) => setCategory(e.target.value)}
            className={inputClass}
            {...invalid("category")}
          />
          <datalist id="manual-money-categories">
            {categories.map((c) => (
              <option key={c} value={c} />
            ))}
          </datalist>
          {said("category")}
        </div>
        <div>
          {label("note", "Note (optional)")}
          <input
            id="manual-money-note"
            maxLength={200}
            autoComplete="off"
            value={note}
            onChange={(e) => setNote(e.target.value)}
            className={inputClass}
          />
        </div>
        <div>
          {label("time", "Date and time")}
          <input
            id="manual-money-time"
            type="datetime-local"
            value={when}
            onChange={(e) => setWhen(e.target.value)}
            className={inputClass}
            {...invalid("time")}
          />
          {said("time")}
        </div>
        {failed && (
          <p role="alert" className="text-xs text-status-danger">
            {failed}
          </p>
        )}
        <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
          {row && (
            <button
              type="button"
              disabled={busy}
              onClick={() => (sure ? void run(onDelete) : setSure(true))}
              className={`${buttonClass} mr-auto !text-status-danger`}
            >
              <span aria-live="polite">{sure ? "Click again to delete" : "Delete"}</span>
            </button>
          )}
          <button type="button" disabled={busy} onClick={onClose} className={buttonClass}>
            Cancel
          </button>
          <button
            type="submit"
            disabled={busy}
            className={`${buttonClass} !border-gold-400 !bg-gold-400 !text-ink-950`}
          >
            {row ? "Save" : "Add"}
          </button>
        </div>
      </form>
    </dialog>
  );
}
