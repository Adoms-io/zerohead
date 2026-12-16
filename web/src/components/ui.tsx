import type {
  ButtonHTMLAttributes,
  HTMLAttributes,
  InputHTMLAttributes,
  ReactNode,
  SelectHTMLAttributes,
  TextareaHTMLAttributes,
} from "react";
import { AlertCircle, Loader2, RefreshCw, WifiOff } from "lucide-react";

type ButtonVariant = "primary" | "secondary" | "ghost" | "danger";
type ButtonSize = "sm" | "md";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

const variantClasses: Record<ButtonVariant, string> = {
  primary:
    "bg-[var(--accent-solid)] text-[var(--accent-solid-text)] hover:bg-[var(--accent-solid-hover)] border border-transparent",
  secondary:
    "bg-[var(--surface)] text-[var(--text)] hover:bg-[var(--surface-hover)] border border-[var(--border-strong)]",
  ghost:
    "bg-transparent text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)] border border-transparent",
  danger:
    "bg-[var(--danger-soft)] text-[var(--danger)] hover:opacity-90 border border-[var(--danger)]/35",
};

const sizeClasses: Record<ButtonSize, string> = {
  sm: "min-h-11 sm:min-h-9 px-3 py-1.5 text-sm gap-1.5",
  md: "min-h-11 px-3.5 py-2 text-sm gap-2",
};

export function Button({
  variant = "secondary",
  size = "md",
  className = "",
  type = "button",
  ...props
}: ButtonProps) {
  return (
    <button
      type={type}
      className={`inline-flex items-center justify-center rounded-lg font-medium transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed ${variantClasses[variant]} ${sizeClasses[size]} ${className}`}
      {...props}
    />
  );
}

const controlBase =
  "w-full rounded-lg border border-[var(--border-strong)] bg-[var(--surface)] px-3 py-2 text-base text-[var(--text)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] disabled:opacity-60";

export function Input({
  className = "",
  ...props
}: InputHTMLAttributes<HTMLInputElement>) {
  return <input className={`${controlBase} min-h-11 ${className}`} {...props} />;
}

export function Select({
  className = "",
  ...props
}: SelectHTMLAttributes<HTMLSelectElement>) {
  return <select className={`${controlBase} min-h-11 ${className}`} {...props} />;
}

export function Textarea({
  className = "",
  ...props
}: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return <textarea className={`${controlBase} ${className}`} {...props} />;
}

/**
 * Text with `inline code` in backticks: the code is shown in a monospace span and the backticks
 * are not shown. An unmatched backtick stays as typed.
 */
export function Ticked({ text }: { text: string }) {
  const parts = text.split("`");
  if (parts.length % 2 === 0) return <>{text}</>;
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? (
          <code key={i} className="rounded bg-[var(--surface-hover)] px-1 font-mono text-[0.95em]">
            {part}
          </code>
        ) : (
          part
        ),
      )}
    </>
  );
}

export function Field({
  label,
  htmlFor,
  hint,
  error,
  children,
}: {
  label: string;
  htmlFor?: string;
  hint?: string;
  error?: string | null;
  children: ReactNode;
}) {
  return (
    <div className="space-y-1.5">
      <label
        htmlFor={htmlFor}
        className="block text-sm font-medium text-[var(--text)]"
      >
        {label}
      </label>
      {children}
      {hint && !error ? (
        <p className="text-xs text-[var(--text-muted)]">
          <Ticked text={hint} />
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="text-xs text-[var(--danger)]">
          {error}
        </p>
      ) : null}
    </div>
  );
}

export function Card({
  className = "",
  children,
  ...rest
}: HTMLAttributes<HTMLDivElement> & {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={`rounded-xl border border-[var(--border)] bg-[var(--surface)] ${className}`}
      {...rest}
    >
      {children}
    </div>
  );
}

export function InlineAlert({
  tone = "error",
  className = "",
  children,
  ...rest
}: HTMLAttributes<HTMLDivElement> & {
  tone?: "error" | "success" | "warning";
  className?: string;
  children: ReactNode;
}) {
  const styles =
    tone === "success"
      ? "border-[var(--success)]/35 bg-[var(--success-soft)] text-[var(--success)]"
      : tone === "warning"
        ? "border-[var(--border-strong)] bg-[var(--surface-subtle)] text-[var(--text)]"
        : "border-[var(--danger)]/35 bg-[var(--danger-soft)] text-[var(--danger)]";
  return (
    <div
      role={tone === "error" ? "alert" : "status"}
      className={`rounded-lg border px-3 py-2 text-xs break-words ${styles} ${className}`}
      {...rest}
    >
      {children}
    </div>
  );
}

export function LoadingState({ label = "Loading…" }: { label?: string }) {
  return (
    <div
      role="status"
      aria-live="polite"
      className="flex items-center justify-center gap-2.5 py-14 text-sm text-[var(--text-muted)]"
    >
      <Loader2 className="h-4 w-4 animate-spin text-[var(--accent)]" aria-hidden="true" />
      <span>{label}</span>
    </div>
  );
}

export function OfflineState({
  resource,
  onReconnect,
}: {
  resource: string;
  onReconnect?: () => void;
}) {
  return (
    <div
      role="status"
      className="flex flex-col items-center justify-center rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--surface)] px-5 py-12 text-center"
    >
      <div className="mb-3 flex h-10 w-10 items-center justify-center rounded-full bg-[var(--surface-subtle)] text-[var(--text-secondary)]">
        <WifiOff className="h-5 w-5" aria-hidden="true" />
      </div>
      <h2 className="text-base font-semibold text-[var(--text)]">
        Offline — cannot load {resource}
      </h2>
      <p className="mt-1 max-w-sm text-sm text-[var(--text-muted)]">
        Reconnect to the zerohead server to fetch the latest {resource}.
      </p>
      {onReconnect ? (
        <div className="mt-4">
          <Button variant="secondary" onClick={onReconnect}>
            <RefreshCw className="h-4 w-4" aria-hidden="true" />
            Reconnect
          </Button>
        </div>
      ) : null}
    </div>
  );
}

export function EmptyState({
  icon,
  title,
  description,
  action,
}: {
  icon?: ReactNode;
  title: string;
  description: string;
  action?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--surface)] px-5 py-12 text-center">
      {icon ? (
        <div className="mb-3 flex h-10 w-10 items-center justify-center rounded-full bg-[var(--surface-subtle)] text-[var(--text-muted)]">
          {icon}
        </div>
      ) : null}
      <h2 className="text-base font-semibold text-[var(--text)]">{title}</h2>
      <p className="mt-1 max-w-sm text-sm text-[var(--text-muted)]">{description}</p>
      {action ? <div className="mt-4">{action}</div> : null}
    </div>
  );
}

export function ErrorState({
  title = "Something went wrong",
  message,
  onRetry,
}: {
  title?: string;
  message: string;
  onRetry?: () => void;
}) {
  return (
    <div
      role="alert"
      className="rounded-xl border border-[var(--danger)]/35 bg-[var(--danger-soft)] p-4 text-sm"
    >
      <div className="flex items-start gap-2.5">
        <AlertCircle
          className="mt-0.5 h-4 w-4 shrink-0 text-[var(--danger)]"
          aria-hidden="true"
        />
        <div className="min-w-0 flex-1">
          <p className="font-medium text-[var(--text)]">{title}</p>
          <p className="mt-0.5 text-[var(--text-secondary)] break-words">{message}</p>
          {onRetry ? (
            <Button size="sm" variant="secondary" className="mt-3" onClick={onRetry}>
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
              Try again
            </Button>
          ) : null}
        </div>
      </div>
    </div>
  );
}

export function PageHeader({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
      <div className="min-w-0">
        <h1 className="screen-title text-lg font-semibold tracking-tight text-[var(--text)] sm:text-xl">
          {title}
        </h1>
        {subtitle ? (
          <p className="mt-0.5 text-sm text-[var(--text-muted)]">{subtitle}</p>
        ) : null}
      </div>
      {actions ? <div className="flex items-center gap-2">{actions}</div> : null}
    </div>
  );
}
