/** What `y` can copy about a commit, like lazygit's "Copy commit attribute to clipboard" menu. */
export type CommitCopyInfo = { id: string; author: string; email: string; date: string; message: string; tags: string[]; url: string | null };
/** `key` is the accelerator pressed in the open menu (Vim keys); none of them is a menu navigation key (h j k l q). */
export type CopyChoice = { label: string; key: string; text: string | (() => Promise<string>) };

/** Subject is the first line; the body is everything after the blank line that follows it. */
export function splitMessage(message: string): { subject: string; body: string } {
  const text = message.replace(/\r\n/g, "\n").replace(/\s+$/, "");
  const at = text.indexOf("\n");
  if (at < 0) return { subject: text, body: "" };
  return { subject: text.slice(0, at), body: text.slice(at + 1).replace(/^\n+/, "") };
}

/** Host and `owner/repo` path of a network remote URL, without credentials or `.git`; null for local paths. */
function parseRemote(remoteUrl: string): { host: string; repository: string; web: string } | null {
  const match = /^(?:(https?):\/\/(?:[^@/]+@)?|ssh:\/\/(?:[^@/]+@)?|git:\/\/|[\w.-]+@)([^/:]+)(:\d+)?[/:](.+?)(?:\.git)?\/?$/.exec(remoteUrl.trim());
  if (!match) return null;
  const scheme = match[1]?.toLowerCase(), host = match[2].toLowerCase(), repository = match[4].replace(/^\/+/, "");
  if (!/^[\w.-]+\/[\w./-]+$/.test(repository)) return null;
  // Only an HTTP(S) port belongs to the web server; an SSH port does not.
  const web = `${scheme ?? "https"}://${host}${scheme ? match[3] ?? "" : ""}`;
  return { host, repository, web };
}

/**
 * Web page of the repository a remote points to. An SSH or git:// remote is assumed to be served over HTTPS on the same
 * host, which holds for GitHub, GitLab, Bitbucket, Gitea/Forgejo and most self-hosted servers; null for local paths.
 */
export function repositoryWebUrl(remoteUrl: string): string | null {
  const remote = parseRemote(remoteUrl);
  if (!remote) return null;
  const azure = remote.host === "ssh.dev.azure.com" && /^v3\/([^/]+)\/([^/]+)\/([^/]+)$/.exec(remote.repository);
  if (azure) return `https://dev.azure.com/${azure[1]}/${azure[2]}/_git/${azure[3]}`;
  return `${remote.web}/${remote.repository}`;
}

/** Web URL of a commit for the well-known hosts; null for anything else (self-hosted, local paths). */
export function commitUrl(remoteUrl: string, id: string): string | null {
  const remote = parseRemote(remoteUrl);
  if (!remote) return null;
  const { host, repository } = remote;
  if (host === "github.com" || host === "codeberg.org") return `https://${host}/${repository}/commit/${id}`;
  if (host === "gitlab.com") return `https://${host}/${repository}/-/commit/${id}`;
  if (host === "bitbucket.org") return `https://${host}/${repository}/commits/${id}`;
  return null;
}

/** The menu entries, in lazygit's order; entries that would copy nothing are left out. */
export function copyChoices(info: CommitCopyInfo, diff: () => Promise<string>, patch: () => Promise<string>): CopyChoice[] {
  const { subject, body } = splitMessage(info.message);
  const choices: CopyChoice[] = [
    { label: "Commit hash", key: "y", text: info.id },
    { label: "Abbreviated hash", key: "i", text: info.id.slice(0, 8) },
    { label: "Commit subject", key: "s", text: subject },
  ];
  if (body) choices.push({ label: "Commit message body", key: "b", text: body });
  choices.push({ label: "Full commit message", key: "m", text: info.message.replace(/\s+$/, "") });
  choices.push({ label: "Author", key: "a", text: info.email ? `${info.author} <${info.email}>` : info.author });
  choices.push({ label: "Date", key: "e", text: info.date });
  if (info.url) choices.push({ label: "Commit URL", key: "u", text: info.url });
  choices.push({ label: "Commit diff", key: "d", text: diff });
  // The email-style patch that "Apply patch from clipboard" (and git am / git apply) accepts.
  choices.push({ label: "Commit patch", key: "p", text: patch });
  if (info.tags.length) choices.push({ label: "Tags", key: "t", text: info.tags.join("\n") });
  return choices;
}
