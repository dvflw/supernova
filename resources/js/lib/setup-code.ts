/**
 * The installer's one-time code, from the part of the address after `#`,
 * which browsers never send to a server.
 */
export function codeFromAddress(): string {
  const hash = new URLSearchParams(window.location.hash.slice(1));
  return hash.get("code") ?? "";
}

const key = "setup-code";

/** Remembers the code in this tab, to hand it on when the address changes. */
export function keepCode(code: string) {
  window.sessionStorage.setItem(key, code);
}

/** The end of an address that hands the kept code on. */
export function codeHash(): string {
  const code = window.sessionStorage.getItem(key);
  return code ? `#code=${encodeURIComponent(code)}` : "";
}
