/**
 * "Email me news about zerohead": the one box of every sign-up form and of Settings on the
 * hosted app (plan/18). Never ticked for anyone, never required. A tick only asks: the service
 * sends the address a confirmation email, and nobody is opted in before its link is pressed.
 */
export function NewsByEmailBox({
  checked,
  onChange,
  disabled = false,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <div className="space-y-1">
      <label className="flex min-h-11 cursor-pointer items-center gap-2.5 text-sm text-[var(--text)] sm:min-h-0">
        <input
          type="checkbox"
          name="marketing_opt_in"
          checked={checked}
          onChange={(event) => onChange(event.target.checked)}
          disabled={disabled}
          className="h-4 w-4 shrink-0 rounded accent-[var(--accent-solid)]"
        />
        Email me news about zerohead
      </label>
      <p className="text-xs text-[var(--text-muted)]">
        Resend sends the email. We ask you to confirm by email first, and you can unsubscribe at
        any time.
      </p>
    </div>
  );
}
