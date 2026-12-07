import { describe, expect, it } from "vitest";
import {
  MCP_CLIENT_ID_MAX_BYTES,
  claudeCodeCommand,
  claudeDesktopConfig,
  clientIdBytes,
  clientIdProblem,
  codexConfig,
  genericStdio,
  localLaunch,
  powershellQuote,
  tomlString,
} from "./mcpLocalSetup";

const cli = String.raw`C:\Program Files\AudioRouter\audiorouter-cli.exe`;
const database = String.raw`C:\Users\Renée O'Brien\AudioRouter\main.sqlite`;
const pipe = String.raw`\\.\pipe\audiorouter-control`;
const clientId = "audiorouter-local";

describe("local launch definition", () => {
  it("uses one ordered definition for every format", () => {
    expect(localLaunch(cli, clientId, database, pipe)).toEqual({
      executable: cli,
      args: ["mcp", "serve", "--client-id", clientId, "--database", database, "--pipe", pipe],
    });
  });

  it("keeps installed paths verbatim, without placeholders", () => {
    const launch = localLaunch(cli, clientId, database, pipe);
    expect(launch.executable).toBe(cli);
    expect(launch.args).toContain(database);
    expect(launch.args).toContain(pipe);
    expect(launch.args.join(" ")).not.toContain("PATH_TO_");
  });
});

describe("TOML escaping", () => {
  it("escapes backslashes, quotes and control characters", () => {
    expect(tomlString(String.raw`C:\a\b`)).toBe(String.raw`"C:\\a\\b"`);
    expect(tomlString(`say "hi"`)).toBe(String.raw`"say \"hi\""`);
    expect(tomlString("line\nnext")).toBe(String.raw`"line\nnext"`);
    expect(tomlString("\u0001")).toBe(String.raw`"\u0001"`);
  });

  it("produces a Codex entry with the exact paths and identity", () => {
    const config = codexConfig(cli, clientId, database, pipe);
    expect(config.startsWith("[mcp_servers.audiorouter]")).toBe(true);
    expect(config).toContain(String.raw`command = "C:\\Program Files\\AudioRouter\\audiorouter-cli.exe"`);
    expect(config).toContain(`"${clientId}"`);
    expect(config).toContain(String.raw`"C:\\Users\\Renée O'Brien\\AudioRouter\\main.sqlite"`);
    expect(config).toContain(String.raw`"\\\\.\\pipe\\audiorouter-control"`);
    expect(config.split("\n")).toHaveLength(3);
  });
});

describe("Claude Desktop JSON", () => {
  it("round-trips spaces, apostrophes, Unicode and pipe backslashes", () => {
    const parsed = JSON.parse(claudeDesktopConfig(cli, clientId, database, pipe));
    expect(parsed.mcpServers.audiorouter.command).toBe(cli);
    expect(parsed.mcpServers.audiorouter.args).toEqual([
      "mcp",
      "serve",
      "--client-id",
      clientId,
      "--database",
      database,
      "--pipe",
      pipe,
    ]);
    expect(Object.keys(parsed)).toEqual(["mcpServers"]);
  });
});

describe("Claude Code command", () => {
  it("selects stdio, the separate -- terminator and doubled quotes", () => {
    const command = claudeCodeCommand(cli, clientId, database, pipe);
    expect(command).toMatch(/^claude mcp add --scope user --transport stdio audiorouter -- /);
    expect(command).toContain("'C:\\Program Files\\AudioRouter\\audiorouter-cli.exe'");
    expect(command).toContain("'C:\\Users\\Renée O''Brien\\AudioRouter\\main.sqlite'");
    expect(command).toContain("'\\\\.\\pipe\\audiorouter-control'");
    expect(command).toContain("'--client-id' 'audiorouter-local'");
  });

  it("quotes a bare apostrophe safely", () => {
    expect(powershellQuote("a'b")).toBe("'a''b'");
    expect(powershellQuote("Renée’s PC")).toBe("'Renée’’s PC'");
  });

  it("does not emit a launch argument that Claude Code would expand", () => {
    expect(claudeCodeCommand(cli, "studio-${USERNAME}", database, pipe)).toBeNull();
    expect(claudeCodeCommand(cli, clientId, "C:\\${USER:-studio}\\main.sqlite", pipe)).toBeNull();
    expect(claudeCodeCommand("C:\\${APP}\\audiorouter.exe", clientId, database, pipe)).toBeNull();
    expect(claudeCodeCommand(cli, clientId, database, "${PIPE}")).toBeNull();
  });
});

describe("generic STDIO form", () => {
  it("separates the executable from JSON arguments", () => {
    const form = genericStdio(cli, clientId, database, pipe);
    expect(form.executable).toBe(cli);
    expect(JSON.parse(form.arguments)).toEqual(localLaunch(cli, clientId, database, pipe).args);
  });
});

describe("connection name validation", () => {
  it("counts UTF-8 bytes, not characters", () => {
    expect(clientIdBytes("é")).toBe(2);
    expect(clientIdProblem("é".repeat(64))).toBeNull();
    expect(clientIdProblem("é".repeat(65))).toBe("tooLong");
  });

  it("blocks empty, oversized and control-character names", () => {
    expect(clientIdProblem("  ")).toBe("empty");
    expect(clientIdProblem("x".repeat(MCP_CLIENT_ID_MAX_BYTES + 1))).toBe("tooLong");
    expect(clientIdProblem("bad\nname")).toBe("control");
    expect(clientIdProblem(" -studio ")).toBe("control");
    expect(clientIdProblem("audiorouter-local")).toBeNull();
  });

  it("does not rewrite a valid name", () => {
    expect(clientIdProblem("Renée's Codex")).toBeNull();
    expect(clientIdProblem('Test "Quote"', "claude-code")).toBe("nativeQuote");
    expect(clientIdProblem('Test "Quote"', "claude-desktop")).toBeNull();
    expect(clientIdProblem("Studio name\\", "claude-code")).toBe("nativeQuote");
    expect(clientIdProblem("Studio name\\", "claude-desktop")).toBeNull();
    expect(clientIdProblem("studio-${USERNAME}", "claude-code")).toBe("claudeExpansion");
    expect(clientIdProblem("studio-${USERNAME}", "codex")).toBeNull();
  });
});
