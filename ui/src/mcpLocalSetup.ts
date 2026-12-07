/**
 * Pure builders for a local assistant's stdio connection to AudioRouter.
 *
 * One launch definition serves every format. Nothing here opens, reads or
 * writes a vendor configuration file; the desktop only displays text and
 * copies it at the person's request.
 */

/** The backend's `MAX_ENTITY_ID_BYTES`; a connection name over this is rejected. */
export const MCP_CLIENT_ID_MAX_BYTES = 128;

/** The server entry name used in every vendor configuration. */
export const MCP_SERVER_ENTRY = "audiorouter";

export type LocalAssistantId = "codex" | "claude-code" | "claude-desktop" | "chatgpt-desktop" | "other";

export type LocalLaunch = {
  executable: string;
  args: string[];
};

export type ClientIdProblem = "empty" | "tooLong" | "control" | "nativeQuote" | "claudeExpansion";

function usesClaudeCodeExpansion(value: string): boolean {
  // Claude Code substitutes these expressions when launching MCP, even if
  // PowerShell received them literally when the entry was added.
  return value.includes("${");
}

function hasControlCharacter(value: string): boolean {
  for (const character of value) {
    const code = character.codePointAt(0) ?? 0;
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

/** Number of UTF-8 bytes, the unit the backend enforces for a client ID. */
export function clientIdBytes(value: string): number {
  return new TextEncoder().encode(value).length;
}

/**
 * A connection name must be non-empty, within the backend's byte limit and
 * free of control characters. A rejected name is blocked, never rewritten.
 */
export function clientIdProblem(value: string, assistant?: LocalAssistantId): ClientIdProblem | null {
  const trimmed = value.trim();
  if (!trimmed) return "empty";
  if (clientIdBytes(trimmed) > MCP_CLIENT_ID_MAX_BYTES) return "tooLong";
  if (trimmed.startsWith("-") || hasControlCharacter(trimmed)) return "control";
  if (assistant === "claude-code" && usesClaudeCodeExpansion(trimmed)) return "claudeExpansion";
  // Windows PowerShell 5.1 strips literal double quotes, and a trailing
  // backslash can escape an argument boundary when the name contains spaces.
  if (assistant === "claude-code" && (trimmed.includes('"') || trimmed.endsWith("\\"))) return "nativeQuote";
  return null;
}

/** The single ordered launch definition every local format is built from. */
export function localLaunch(cli: string, clientId: string, database: string, pipe: string): LocalLaunch {
  return {
    executable: cli,
    args: ["mcp", "serve", "--client-id", clientId, "--database", database, "--pipe", pipe],
  };
}

/** A TOML basic string: backslashes, quotes and control characters escaped. */
export function tomlString(value: string): string {
  let escaped = '"';
  for (const character of value) {
    const code = character.codePointAt(0) ?? 0;
    if (character === '"') escaped += '\\"';
    else if (character === "\\") escaped += "\\\\";
    else if (character === "\n") escaped += "\\n";
    else if (character === "\r") escaped += "\\r";
    else if (character === "\t") escaped += "\\t";
    else if (code < 0x20 || code === 0x7f) escaped += `\\u${code.toString(16).padStart(4, "0")}`;
    else escaped += character;
  }
  return `${escaped}"`;
}

function tomlArray(values: string[]): string {
  return `[${values.map(tomlString).join(", ")}]`;
}

/** Codex `config.toml` entry. The same block also fits ChatGPT desktop. */
export function codexConfig(cli: string, clientId: string, database: string, pipe: string): string {
  const launch = localLaunch(cli, clientId, database, pipe);
  return [
    `[mcp_servers.${MCP_SERVER_ENTRY}]`,
    `command = ${tomlString(launch.executable)}`,
    `args = ${tomlArray(launch.args)}`,
  ].join("\n");
}

/** Claude Desktop `claude_desktop_config.json` entry, merge-only. */
export function claudeDesktopConfig(cli: string, clientId: string, database: string, pipe: string): string {
  const launch = localLaunch(cli, clientId, database, pipe);
  return JSON.stringify(
    {
      mcpServers: {
        [MCP_SERVER_ENTRY]: { command: launch.executable, args: launch.args },
      },
    },
    null,
    2,
  );
}

/** PowerShell single-quoted literal: a quote is doubled, everything else literal. */
export function powershellQuote(value: string): string {
  // PowerShell treats curly apostrophes as delimiters too.
  return `'${value.replace(/['\u2018-\u201b]/g, "$&$&")}'`;
}

/** Claude Code user-scope add command, stdio transport, exact installed paths. */
export function claudeCodeCommand(cli: string, clientId: string, database: string, pipe: string): string | null {
  const launch = localLaunch(cli, clientId, database, pipe);
  const argumentsAndCommand = [launch.executable, ...launch.args];
  if (argumentsAndCommand.some(usesClaudeCodeExpansion)) return null;
  const command = argumentsAndCommand.map(powershellQuote).join(" ");
  return `claude mcp add --scope user --transport stdio ${MCP_SERVER_ENTRY} -- ${command}`;
}

/** Executable and JSON arguments for a generic MCP app's STDIO form. */
export function genericStdio(
  cli: string,
  clientId: string,
  database: string,
  pipe: string,
): {
  executable: string;
  arguments: string;
} {
  const launch = localLaunch(cli, clientId, database, pipe);
  return { executable: launch.executable, arguments: JSON.stringify(launch.args) };
}
