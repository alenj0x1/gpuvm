import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { IconAlertTriangle, IconCheck, IconCopy, IconDeviceFloppy, IconDots, IconEraser, IconKey, IconLoader2, IconLock, IconLockOff, IconLockOpen, IconPassword, IconPhoto, IconTrash, IconVideo, IconDownload } from "@tabler/icons-react";
import type { LockMachine, LockReply, LockStatus, VaultCapture, VmOverview, WipeStatus } from "./types";
import { api, lock, type LockSecret } from "./api";
import { MachineIcon, patternVariant } from "./machineIcon";
import { humanError, portalRoot } from "./ui";
import { locale, t, translateModule } from "./i18n";

export const RECOVERY_DIGITS = 48;
const MIN_CHARS = 8;

const digitsOf = (s: string) => s.replace(/\D/g, "").slice(0, RECOVERY_DIGITS);
const groups = (digits: string) => digits.match(/.{1,6}/g)?.join("-") ?? "";

function waitText(ms: number) {
  const s = Math.max(1, Math.ceil(ms / 1000));
  return s < 60 ? t("{n} s", { n: s }) : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** The message for a lock command that failed, in the person's words. */
function replyError(r: LockReply): string {
  switch (r.code) {
    case "wrong_password": return t("Wrong password");
    case "wrong_recovery_key": return t("That recovery key isn't this machine's");
    case "bad_recovery_key": return t("The recovery key has 48 digits");
    case "bad_password": return t("At least {n} characters", { n: MIN_CHARS });
    case "running": return t("Shut down every machine first. The wipe fills the drive for a while.");
    case "no_space": return t("There isn't enough free space on this PC's disk to encrypt it");
    case "busy": return t("Another lock task is running. Try again in a moment.");
    default: return humanError(r.error ?? "Unknown error");
  }
}

function useNow(on: boolean) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!on) return;
    const id = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(id);
  }, [on]);
  return now;
}

function useEscape(onClose: () => void, enabled = true) {
  useEffect(() => {
    if (!enabled) return;
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose, enabled]);
}

function SecretInput({ recovery, value, onChange, id, autoFocus, disabled, label }: {
  recovery: boolean; value: string; onChange: (v: string) => void; id: string; autoFocus?: boolean; disabled?: boolean; label: string;
}) {
  return recovery ? (
    <input id={id} className="text-input lock-key-input" value={value} autoFocus={autoFocus} disabled={disabled} spellCheck={false} autoComplete="off"
      inputMode="numeric" aria-label={label} placeholder="000000-000000-000000-…" onChange={(e) => onChange(groups(digitsOf(e.target.value)))} />
  ) : (
    <input id={id} type="password" className="text-input" value={value} autoFocus={autoFocus} disabled={disabled} autoComplete="off"
      aria-label={label} placeholder={label} onChange={(e) => onChange(e.target.value)} />
  );
}

const secretOf = (recovery: boolean, value: string): LockSecret => (recovery ? { RecoveryKey: value } : { Password: value });
const secretReady = (recovery: boolean, value: string) => (recovery ? digitsOf(value).length === RECOVERY_DIGITS : value.length > 0);

/** How hard a new password is to guess, from 1 to 4: it only warns, it never blocks. */
function strength(p: string): number {
  if (!p) return 0;
  const kinds = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/].filter((r) => r.test(p)).length;
  let score = 1;
  if (p.length >= MIN_CHARS && kinds >= 2) score++;
  if (p.length >= 12 && kinds >= 3) score++;
  if (p.length >= 16 || (p.length >= 12 && kinds === 4)) score++;
  return Math.min(4, score);
}

function StrengthMeter({ password }: { password: string }) {
  const s = strength(password);
  const label = [t("Weak|password"), t("Weak|password"), t("Fair|password"), t("Good|password"), t("Strong|password")][s];
  return (
    <div className={`lock-meter s${s}`} aria-label={password ? label : undefined}>
      <div className="lock-meter-bars" aria-hidden="true">{[1, 2, 3, 4].map((i) => <span key={i} className={i <= s ? "on" : ""} />)}</div>
      <span className="lock-meter-label">{password ? label : ""}</span>
    </div>
  );
}

function NewPasswordFields({ password, repeat, setPassword, setRepeat, disabled, autoFocus, labels }: {
  password: string; repeat: string; setPassword: (v: string) => void; setRepeat: (v: string) => void; disabled?: boolean; autoFocus?: boolean;
  labels: [string, string];
}) {
  const short = password.length > 0 && password.length < MIN_CHARS;
  const mismatch = repeat.length > 0 && repeat !== password;
  return (
    <>
      <div className="field">
        <label className="field-top" htmlFor="lock-new"><span>{labels[0]}</span></label>
        <input id="lock-new" type="password" className="text-input" value={password} autoFocus={autoFocus} disabled={disabled} autoComplete="new-password"
          onChange={(e) => setPassword(e.target.value)} />
        <StrengthMeter password={password} />
        {short && <span className="error-text">{t("At least {n} characters", { n: MIN_CHARS })}</span>}
      </div>
      <div className="field">
        <label className="field-top" htmlFor="lock-repeat"><span>{labels[1]}</span></label>
        <input id="lock-repeat" type="password" className="text-input" value={repeat} disabled={disabled} autoComplete="new-password"
          onChange={(e) => setRepeat(e.target.value)} />
        {mismatch && <span className="error-text">{t("The passwords don't match")}</span>}
      </div>
    </>
  );
}
const newPasswordOk = (p: string, r: string) => p.length >= MIN_CHARS && p === r;

/* ---------- The page of a locked machine ---------- */

export function LockedPage({ vm, onUnlocked, onRemoved }: { vm: VmOverview; onUnlocked: () => void; onRemoved: () => void }) {
  const [recovery, setRecovery] = useState(false);
  const [value, setValue] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [waitUntil, setWaitUntil] = useState(0);
  const [menu, setMenu] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const now = useNow(waitUntil > Date.now());
  const waiting = waitUntil > now;
  useEffect(() => {
    lock.status(vm.name).then((r) => { const ms = r.data[0]?.machines[0]?.waitMs; if (ms) setWaitUntil(Date.now() + ms); }).catch(() => {});
  }, [vm.name]);
  useEffect(() => {
    if (!menu) return;
    const close = (e: PointerEvent) => { if (!menuRef.current?.contains(e.target as Node)) setMenu(false); };
    window.addEventListener("pointerdown", close, true);
    return () => window.removeEventListener("pointerdown", close, true);
  }, [menu]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy || waiting || !secretReady(recovery, value)) return;
    setBusy(true); setError("");
    try {
      const r = await lock.unlock(vm.name, secretOf(recovery, value));
      if (r.ok) { setValue(""); onUnlocked(); return; }
      if (r.code === "throttled") setWaitUntil(Date.now() + (r.waitMs ?? 30000));
      else setError(replyError(r));
    } catch (err) { setError(humanError(err)); }
    finally { setBusy(false); }
  };
  const label = recovery ? t("Recovery key") : t("Password");
  return (
    <div className="main lock-page">
      <div className="lock-page-top" ref={menuRef}>
        <button type="button" className="icon-btn" aria-label={t("More options")} aria-haspopup="menu" aria-expanded={menu} onClick={() => setMenu((m) => !m)}><IconDots size={18} /></button>
        {menu && (
          <div className="menu" role="menu">
            <button role="menuitem" className="danger" onClick={() => { setMenu(false); setConfirm(true); }}><IconTrash size={16} />{t("Delete machine")}</button>
          </div>
        )}
      </div>
      <div className="lock-center">
        <span className="lock-box"><IconLock size={28} stroke={1.6} /></span>
        <h1 title={vm.name}>{t("{name} is locked", { name: vm.name })}</h1>
        <p>{t("Its disk and everything in it are encrypted")}</p>
        <form className={`lock-form${recovery ? " recovery" : ""}`} onSubmit={submit}>
          <SecretInput key={recovery ? "key" : "pass"} recovery={recovery} value={value} id="lock-secret" autoFocus label={label}
            onChange={(v) => { setValue(v); setError(""); }} />
          <button type="submit" className="primary" disabled={busy || waiting || !secretReady(recovery, value)}>
            {busy ? <IconLoader2 size={17} className="spin" /> : <IconLockOpen size={17} />}{busy ? t("Unlocking") : t("Unlock")}
          </button>
        </form>
        <span className={`lock-message${error ? " error-text" : ""}`} role="status">
          {waiting ? t("Too many tries. Try again in {time}", { time: waitText(waitUntil - now) }) : error}
        </span>
        <button type="button" className="lock-link" onClick={() => { setRecovery(!recovery); setValue(""); setError(""); }}>
          {recovery ? t("Use the password") : t("Use the recovery key")}
        </button>
      </div>
      {confirm && <ConfirmLockedRemove name={vm.name} onClose={() => setConfirm(false)} onRemoved={onRemoved} />}
    </div>
  );
}

function ConfirmLockedRemove({ name, onClose, onRemoved }: { name: string; onClose: () => void; onRemoved: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEscape(onClose, !busy);
  return createPortal(
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="dialog narrow" role="dialog" aria-modal="true" aria-label={t("Delete {name}", { name })}>
        <div className="dialog-head"><MachineIcon name={name} size={40} radius={10} gray /><h2>{t("Delete {name}", { name })}</h2></div>
        <p className="dialog-text">{t("It's locked, so it's deleted with its disk and everything in it. It's lost for good.")}</p>
        {error && <span className="error-text">{error}</span>}
        <div className="dialog-foot">
          <button className="btn ghost" onClick={onClose} disabled={busy}>{t("Cancel")}</button>
          <button className="btn danger-fill" disabled={busy} onClick={async () => {
            setBusy(true); setError("");
            try { await api.remove(name, true); onClose(); onRemoved(); }
            catch (e) { setError(humanError(e)); setBusy(false); }
          }}>{busy ? <IconLoader2 size={16} className="spin" /> : <IconTrash size={16} />}{t("Delete")}</button>
        </div>
      </div>
    </div>,
    portalRoot());
}

/* ---------- Enabling a lock: a flow that outlives the machine page (the page turns into the locked one) ---------- */

type Flow = { vm: string; running: boolean } | null;
let flow: Flow = null;
const flowSubs = new Set<() => void>();
const setFlow = (f: Flow) => { flow = f; flowSubs.forEach((s) => s()); };
export const openLockFlow = (vm: string, running: boolean) => setFlow({ vm, running });

export function LockFlowHost({ onChanged }: { onChanged: () => void }) {
  const current = useSyncExternalStore((f) => { flowSubs.add(f); return () => flowSubs.delete(f); }, () => flow);
  if (!current) return null;
  return <EnableLock key={current.vm} vm={current.vm} running={current.running} onChanged={onChanged} onClose={() => setFlow(null)} />;
}

type Step = "password" | "key" | "wipe";

function EnableLock({ vm, running, onChanged, onClose }: { vm: string; running: boolean; onChanged: () => void; onClose: () => void }) {
  const [step, setStep] = useState<Step>("password");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [working, setWorking] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [key, setKey] = useState("");
  const [drive, setDrive] = useState<string | undefined>();
  useEscape(onClose, step === "password" && !working);

  const enable = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newPasswordOk(password, repeat) || working) return;
    setError(""); setWorking(t("Encrypting"));
    const r = await lock.enable(vm, password, `variant-${patternVariant(vm)}`, true, (m) => setWorking(translateModule(m)));
    setWorking(null);
    if (!r.ok || !r.data[0]?.recoveryKey) { setError(replyError(r)); return; }
    setPassword(""); setRepeat("");
    setKey(r.data[0].recoveryKey);
    setDrive(r.data[0].wipe?.offered ? r.data[0].wipe.drive : undefined);
    setStep("key");
    onChanged();
  };

  const head = (icon: React.ReactNode, title: string) => <div className="dialog-head"><span className="lock-dialog-icon">{icon}</span><h2>{title}</h2></div>;
  return createPortal(
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && step === "password" && !working && onClose()}>
      <div className="dialog narrow lock-dialog" role="dialog" aria-modal="true"
        aria-label={step === "password" ? t("Lock with a password") : step === "key" ? t("Recovery key") : t("Wipe free space")}>
        {step === "password" && (
          <>
            {head(<IconLock size={20} />, t("Lock with a password"))}
            <form className="dialog-form" onSubmit={enable}>
              <div className="dialog-body">
                <p className="dialog-text">{t("{name}'s disk, captures and settings are encrypted on this PC. Only this password or its recovery key opens it.", { name: vm })}</p>
                <NewPasswordFields password={password} repeat={repeat} setPassword={setPassword} setRepeat={setRepeat} disabled={!!working} autoFocus
                  labels={[t("Password"), t("Repeat the password")]} />
                {running && <p className="lock-note"><IconAlertTriangle size={15} />{t("The machine shuts down to encrypt it")}</p>}
                {error && <span className="error-text">{error}</span>}
              </div>
              <div className="dialog-foot">
                <button type="button" className="btn ghost" onClick={onClose} disabled={!!working}>{t("Cancel")}</button>
                <button type="submit" className="primary compact" disabled={!!working || !newPasswordOk(password, repeat)}>
                  {working ? <IconLoader2 size={16} className="spin" /> : <IconLock size={16} />}<span className="ellipsis">{working ?? t("Lock")}</span>
                </button>
              </div>
            </form>
          </>
        )}
        {step === "key" && (
          <>
            {head(<IconKey size={20} />, t("Recovery key"))}
            <RecoveryKeyStep vm={vm} recoveryKey={key} onDone={() => { setKey(""); if (drive) setStep("wipe"); else onClose(); }} />
          </>
        )}
        {step === "wipe" && (
          <>
            {head(<IconEraser size={20} />, t("Wipe free space"))}
            <WipeStep drive={drive} onClose={onClose} />
          </>
        )}
      </div>
    </div>,
    portalRoot());
}

function RecoveryKeyStep({ vm, recoveryKey, onDone }: { vm: string; recoveryKey: string; onDone: () => void }) {
  const [copied, setCopied] = useState(false);
  const [saved, setSaved] = useState<string | null>(null);
  const [error, setError] = useState("");
  const parts = recoveryKey.split("-");
  return (
    <>
      <div className="dialog-body">
        <div className="lock-once"><span className="lock-warn-icon"><IconAlertTriangle size={16} /></span><strong>{t("Shown only once")}</strong></div>
        <p className="dialog-text">{t("If you forget the password, it's the only way to open {name}. Keep it somewhere other than this PC.", { name: vm })}</p>
        <div className="lock-key" aria-label={t("Recovery key")}>
          {parts.map((p, i) => <span key={i}>{p}</span>)}
        </div>
        {error ? <span className="error-text">{error}</span> : saved && <span className="hint lock-saved"><IconCheck size={14} />{t("Saved in {name}", { name: saved.split("\\").pop() ?? saved })}</span>}
      </div>
      <div className="dialog-foot">
        <button type="button" className="btn" onClick={() => navigator.clipboard.writeText(recoveryKey).then(() => { setCopied(true); setTimeout(() => setCopied(false), 2000); }).catch((e) => setError(humanError(e)))}>
          {copied ? <IconCheck size={16} /> : <IconCopy size={16} />}{copied ? t("Copied|key") : t("Copy")}
        </button>
        <button type="button" className="btn" onClick={() => { setError(""); lock.saveKey(vm, recoveryKey).then((p) => p && setSaved(p)).catch((e) => setError(humanError(e))); }}>
          <IconDeviceFloppy size={16} />{t("Save")}
        </button>
        <button type="button" className="primary compact" onClick={onDone}><IconCheck size={16} />{t("I saved it")}</button>
      </div>
    </>
  );
}

function WipeStep({ drive, onClose }: { drive?: string; onClose: () => void }) {
  const [wipe, setWipe] = useState<WipeStatus | null>(null);
  const [started, setStarted] = useState(false);
  const [error, setError] = useState("");
  const running = !!wipe?.running;
  useEscape(onClose, !running);
  useEffect(() => {
    lock.wipe().then((r) => { if (r.ok && r.data[0]?.running) { setWipe(r.data[0]); setStarted(true); } }).catch(() => {});
  }, []);
  useEffect(() => {
    if (!running) return;
    const id = setInterval(() => { lock.wipe().then((r) => { if (r.ok && r.data[0]) setWipe(r.data[0]); }).catch(() => {}); }, 1000);
    return () => clearInterval(id);
  }, [running]);
  const start = async () => {
    setError("");
    const r = await lock.startWipe(drive).catch((e) => ({ ok: false, data: [], error: String(e) }) as LockReply<WipeStatus>);
    if (!r.ok) { setError(replyError(r)); return; }
    setStarted(true);
    setWipe(r.data[0] ?? { running: true, phase: 1, percent: 0 });
  };
  const done = started && !!wipe && !wipe.running;
  const finished = done && !wipe!.stopped && !wipe!.error;
  const pct = Math.floor(wipe?.percent ?? 0);
  return (
    <>
      <div className="dialog-body">
        <p className="dialog-text">{t("Its old files were deleted, but not overwritten on this PC's disk. Wiping the free space overwrites them for good.")}</p>
        <div className="lock-wipe-row">
          <span className="opt-icon"><IconEraser size={17} /></span>
          <div className="opt-text">
            <span className="opt-title">{t("Free space on {drive}", { drive: wipe?.drive ?? drive ?? "C:" })}</span>
            <span className="opt-desc">{running ? t("Pass {phase} of {phases}. You can keep using this PC, but machines can't start until it ends.", { phase: wipe?.phase ?? 1, phases: wipe?.phases ?? 3 })
              : finished ? t("Wiped. The old files can no longer be recovered.")
              : wipe?.stopped ? t("Stopped. You can wipe it again later.")
              : t("Three passes over the free space. It can take a while on a large disk.")}</span>
            {running && <div className="lock-wipe-bar"><span style={{ width: `${pct}%` }} /></div>}
          </div>
        </div>
        {(error || wipe?.error) && <span className="error-text">{error || humanError(wipe!.error)}</span>}
      </div>
      <div className="dialog-foot">
        {running ? (
          <>
            <button type="button" className="btn ghost" onClick={() => lock.stopWipe().then((r) => r.ok && r.data[0] && setWipe(r.data[0])).catch(() => {})}>{t("Cancel")}</button>
            <span className="primary compact busy" role="status"><IconLoader2 size={16} className="spin" />{t("Wiping {pct} %", { pct })}</span>
          </>
        ) : finished ? (
          <button type="button" className="primary compact" onClick={onClose}><IconCheck size={16} />{t("Done")}</button>
        ) : (
          <>
            <button type="button" className="btn ghost" onClick={onClose}>{t("Not now")}</button>
            <button type="button" className="primary compact" onClick={start}><IconEraser size={16} />{t("Wipe free space")}</button>
          </>
        )}
      </div>
    </>
  );
}

/* ---------- Changing the password and removing the lock ---------- */

function CredentialDialog({ vm, mode, onClose, onDone }: { vm: string; mode: "password" | "remove"; onClose: () => void; onDone: () => void }) {
  const [recovery, setRecovery] = useState(false);
  const [secret, setSecret] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [working, setWorking] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [waitUntil, setWaitUntil] = useState(0);
  const now = useNow(waitUntil > Date.now());
  const waiting = waitUntil > now;
  useEscape(onClose, !working);
  const ready = secretReady(recovery, secret) && (mode === "remove" || newPasswordOk(password, repeat)) && !waiting && !working;
  const title = mode === "password" ? t("Change password") : t("Remove the lock");
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready) return;
    setError(""); setWorking(mode === "password" ? t("Saving") : t("Decrypting"));
    const cred = secretOf(recovery, secret);
    const r = mode === "password"
      ? await lock.changePassword(vm, cred, password).catch((err) => ({ ok: false, data: [], error: String(err) }) as LockReply)
      : await lock.disable(vm, cred, (m) => setWorking(translateModule(m)));
    setWorking(null);
    if (r.ok) { onDone(); onClose(); return; }
    if (r.code === "throttled") setWaitUntil(Date.now() + (r.waitMs ?? 30000));
    else setError(replyError(r));
  };
  return createPortal(
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && !working && onClose()}>
      <div className="dialog narrow lock-dialog" role="dialog" aria-modal="true" aria-label={title}>
        <div className="dialog-head"><span className="lock-dialog-icon">{mode === "password" ? <IconPassword size={20} /> : <IconLockOff size={20} />}</span><h2>{title}</h2></div>
        <form className="dialog-form" onSubmit={submit}>
          <div className="dialog-body">
            {mode === "remove" && <p className="dialog-text">{t("{name}'s disk is no longer encrypted on this PC and opens without a password.", { name: vm })}</p>}
            <div className="field">
              <div className="field-top">
                <label htmlFor="lock-current"><span>{recovery ? t("Recovery key") : t("Current password")}</span></label>
                <button type="button" className="lock-link small" onClick={() => { setRecovery(!recovery); setSecret(""); setError(""); }}>
                  {recovery ? t("Use the password") : t("Use the recovery key")}
                </button>
              </div>
              <SecretInput key={recovery ? "key" : "pass"} recovery={recovery} value={secret} id="lock-current" autoFocus disabled={!!working}
                label={recovery ? t("Recovery key") : t("Current password")} onChange={(v) => { setSecret(v); setError(""); }} />
              {waiting ? <span className="error-text">{t("Too many tries. Try again in {time}", { time: waitText(waitUntil - now) })}</span>
                : error && <span className="error-text">{error}</span>}
            </div>
            {mode === "password" && (
              <NewPasswordFields password={password} repeat={repeat} setPassword={setPassword} setRepeat={setRepeat} disabled={!!working}
                labels={[t("New password"), t("Repeat the new password")]} />
            )}
          </div>
          <div className="dialog-foot">
            <button type="button" className="btn ghost" onClick={onClose} disabled={!!working}>{t("Cancel")}</button>
            <button type="submit" className="primary compact" disabled={!ready}>
              {working ? <IconLoader2 size={16} className="spin" /> : mode === "password" ? <IconDeviceFloppy size={16} /> : <IconLockOff size={16} />}
              <span className="ellipsis">{working ?? (mode === "password" ? t("Change password") : t("Remove the lock"))}</span>
            </button>
          </div>
        </form>
      </div>
    </div>,
    portalRoot());
}

/* ---------- The lock's rows in a machine's settings ---------- */

let statusCache: Record<string, LockStatus> = {};

export function LockOptions({ vm, busy, run }: {
  vm: VmOverview; busy: boolean; run: (vm: string, label: string, task: () => Promise<unknown>) => Promise<boolean>;
}) {
  const [status, setStatus] = useState<LockStatus | null>(statusCache[vm.name] ?? null);
  const [dialog, setDialog] = useState<"password" | "remove" | null>(null);
  const load = () => lock.status(vm.name).then((r) => { if (r.ok && r.data[0]) { statusCache[vm.name] = r.data[0]; setStatus(r.data[0]); } }).catch(() => {});
  useEffect(() => { load(); }, [vm.name, vm.state, busy]); // eslint-disable-line react-hooks/exhaustive-deps
  if (vm.disposable || !status) return null;
  const machine: LockMachine | undefined = status.machines[0];
  const state = machine?.state ?? "plain";
  const running = vm.state !== "Off";
  const idle = status.settings.idleMinutes;
  const outside = machine?.outside;
  const row = (icon: React.ReactNode, title: string, desc: string, ctl?: React.ReactNode, cls = "") => (
    <div className={`opt-row${cls}`}>
      <span className="opt-icon">{icon}</span>
      <div className="opt-text"><span className="opt-title">{title}</span><span className="opt-desc">{desc}</span></div>
      {ctl && <div className="opt-ctl">{ctl}</div>}
    </div>
  );
  return (
    <>
    <div className="card">
      <div className="opt-rows">
        {state === "plain" && (!status.edition.supported
          ? row(<IconLock size={17} />, t("Lock with a password"), translateModule(status.edition.reason ?? ""),
              <button className="btn" disabled><IconLock size={16} />{t("Lock with a password")}</button>, " lock-unsupported")
          : row(<IconLock size={17} />, t("Lock with a password"), t("Encrypts its disk, captures and settings. It only opens with your password or its recovery key."),
              <button className="btn" disabled={busy} onClick={() => openLockFlow(vm.name, running)}><IconLock size={16} />{t("Lock with a password")}</button>))}
        {state === "unlocked" && (
          <>
            {row(<IconLockOpen size={17} />, t("Password lock"),
              idle > 0 ? t("Unlocked. It locks when it shuts down, when GpuVM quits and after {n} min unused.", { n: idle }) : t("Unlocked. It locks when it shuts down and when GpuVM quits."),
              <button className="btn" disabled={busy} onClick={() => run(vm.name, t("Locking"), async () => { const r = await lock.lockNow(vm.name); if (!r.ok) throw new Error(r.error ?? "Unknown error"); })}>
                <IconLock size={16} />{running ? t("Shut down and lock") : t("Lock now")}
              </button>)}
            {row(<IconPassword size={17} />, t("Password"), t("Asks for the current one or the recovery key."),
              <button className="btn" disabled={busy} onClick={() => setDialog("password")}><IconPassword size={16} />{t("Change password")}</button>)}
            {row(<IconLockOff size={17} />, t("Remove the lock"), t("Its disk is no longer encrypted on this PC."),
              <button className="btn" disabled={busy || running} title={running ? t("Shut it down first") : undefined} onClick={() => setDialog("remove")}><IconLockOff size={16} />{t("Remove the lock")}</button>)}
            {outside && (outside.sharedDisks.length > 0 || outside.downloads) && row(<IconAlertTriangle size={17} />, t("Outside the encryption"),
              outside.sharedDisks.length
                ? t("Its shared disks ({names}) and the files you accept into Downloads, in the GpuVM folder, aren't encrypted.", { names: outside.sharedDisks.join(", ") })
                : t("The files you accept into Downloads, in the GpuVM folder, aren't encrypted."), undefined, " lock-outside")}
          </>
        )}
        {state === "damaged" && row(<IconAlertTriangle size={17} />, t("Password lock"), t("Its lock can't be read. Use its recovery key or delete the machine."), undefined, " lock-outside")}
      </div>
      {dialog && <CredentialDialog vm={vm.name} mode={dialog} onClose={() => setDialog(null)} onDone={() => { delete statusCache[vm.name]; load(); run(vm.name, t("Saving"), async () => {}); }} />}
    </div>
    {state === "unlocked" && <VaultCaptures vm={vm} />}
    </>
  );
}

const SHOWN = 6;
const capWhen = (ms: number | null) => (ms ? new Date(ms).toLocaleString(locale(), { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }) : "");
const capSize = (n: number | null) => (n == null ? "" : n >= 1e9 ? `${(n / 1e9).toLocaleString(locale(), { maximumFractionDigits: 1 })} GB`
  : n >= 1e6 ? `${(n / 1e6).toLocaleString(locale(), { maximumFractionDigits: 1 })} MB`
  : `${Math.max(1, Math.round(n / 1e3)).toLocaleString(locale())} KB`);

/** The captures kept in an unlocked machine's vault, each one exported on its own to a folder the person picks. */
function VaultCaptures({ vm }: { vm: VmOverview }) {
  const [list, setList] = useState<VaultCapture[] | null>(null);
  const [all, setAll] = useState(false);
  const [doing, setDoing] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [error, setError] = useState<{ file: string; text: string } | null>(null);
  const load = () => lock.captures(vm.name).then((r) => setList(r.ok ? r.data : [])).catch(() => setList([]));
  useEffect(() => { setAll(false); setDone(null); setError(null); load(); }, [vm.name, vm.state]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const id = setInterval(load, 15000);
    return () => clearInterval(id);
  }, [vm.name]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!list) return null;
  const exportOne = async (c: VaultCapture) => {
    setError(null); setDone(null);
    const folder = await lock.pickFolder();
    if (!folder) return;
    setDoing(c.file);
    const r = await lock.exportCapture(vm.name, c.file, folder).catch((e) => ({ ok: false, code: "failed", error: humanError(e) } as LockReply));
    setDoing(null);
    if (r.ok) { setDone(c.file); return; }
    setError({ file: c.file, text: r.code === "exists" ? t("There's already a file with that name in that folder") : translateModule(r.error ?? "") || t("It couldn't be exported") });
    if (r.code === "locked") load();
  };
  const shown = all ? list : list.slice(0, SHOWN);
  return (
    <div className="card">
      <div className="opt-rows">
        <div className="opt-row">
          <span className="opt-icon"><IconPhoto size={17} /></span>
          <div className="opt-text">
            <span className="opt-title">{t("Captures")}</span>
            <span className="opt-desc">{list.length
              ? t("Kept in its encrypted disk. Exporting one leaves a copy on this PC.")
              : t("Its screenshots and recordings are kept in its encrypted disk.")}</span>
          </div>
          {list.length > SHOWN && (
            <div className="opt-ctl">
              <button className="btn ghost" onClick={() => setAll((a) => !a)}>{all ? t("Show fewer") : t("Show all")}</button>
            </div>
          )}
        </div>
        {shown.map((c) => (
          <div className="opt-row" key={c.file}>
            <span className="opt-icon">{c.file.endsWith(".mp4") ? <IconVideo size={17} /> : <IconPhoto size={17} />}</span>
            <div className="opt-text">
              <span className="opt-title" title={c.file}>{c.file}</span>
              <span className={`opt-desc${error?.file === c.file ? " error" : ""}`}>{error?.file === c.file ? error.text : [capWhen(c.at), capSize(c.bytes)].filter(Boolean).join(" · ")}</span>
            </div>
            <div className="opt-ctl">
              <button className="btn" disabled={!!doing} onClick={() => exportOne(c)}>
                {doing === c.file ? <IconLoader2 size={16} className="spin" /> : done === c.file ? <IconCheck size={16} /> : <IconDownload size={16} />}
                {doing === c.file ? t("Exporting") : done === c.file ? t("Exported") : t("Export")}
              </button>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
