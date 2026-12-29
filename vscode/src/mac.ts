/** A Mac to connect to. */
export interface Mac {
  host: string;
  port: number;
  user: string;
}

/** A computer on the network that accepts SSH connections. */
export interface Host {
  address: string;
  name: string | null;
  /** Whether its SSH server looks like the one in macOS. */
  likely_mac: boolean;
}

export function describeHost({ name, likely_mac }: Host): string {
  return name ?? (likely_mac ? 'Probably a Mac' : 'Other computer');
}

/** Reads `user@host` or `user@host:port`. */
export function parseMac(text: string): Mac | undefined {
  const parts = /^([^@\s]+)@(\[[^\]\s]+\]|[^:\s]+)(?::(\d{1,5}))?$/.exec(text.trim());
  if (!parts) return undefined;
  const port = Number(parts[3] ?? 22);
  if (port < 1 || port > 65535) return undefined;
  return { user: parts[1], host: parts[2].replace(/^\[|\]$/g, ''), port };
}

export function describeMac({ user, host, port }: Mac): string {
  const place = host.includes(':') ? `[${host}]` : host;
  return `${user}@${place}${port === 22 ? '' : `:${port}`}`;
}
