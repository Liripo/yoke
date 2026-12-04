export type WorkspaceFileTarget = { path: string; line?: number };

export const loopbackHosts = ["localhost", "127.0.0.1", "[::1]"];

export function httpUrl(address: string): URL | undefined {
  if (!/^https?:\/\//i.test(address)) return;
  try {
    const url = new URL(address);
    if (url.hostname && !url.username && !url.password) return url;
  } catch {
    return;
  }
}

export function localPreviewUrl(address: string): string | undefined {
  const text = address.trim();
  const url = httpUrl(/^(localhost|127\.0\.0\.1|\[::1\])(?=[:/?#]|$)/i.test(text) ? `http://${text}` : text);
  if (url && loopbackHosts.includes(url.hostname)) return url.href;
}

export function workspaceFileTarget(href: string, workspace: string): WorkspaceFileTarget | undefined {
  const match = /^([^?#]+)(?:#L(\d+)(?:-L?\d+)?)?$/.exec(href);
  if (!match) return;

  let path: string;
  try {
    path = decodeURIComponent(match[1]).replace(/\\/g, "/");
  } catch {
    return;
  }

  const position = /:(\d+)(?::\d+)?$/.exec(path);
  if (position) path = path.slice(0, position.index);
  const root = workspace.replace(/\\/g, "/").replace(/\/$/, "");
  if (root && path.startsWith(`${root}/`)) path = path.slice(root.length + 1);
  path = path.replace(/^\.\//, "");
  const segments = path.split("/");
  if (path.includes(":") || path.includes("\0") || segments.some((part) => !part || part === "." || part === "..")) return;
  const line = Number(match[2] ?? position?.[1]);
  return Number.isSafeInteger(line) && line > 0 ? { path, line } : { path };
}
