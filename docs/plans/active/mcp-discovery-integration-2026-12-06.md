# MCP discovery and setup — integration plan (2026-12-06)

## Objective and boundaries

Make the bundled MCP server discoverable through an assistant skill, guided
desktop setup, and the public setup guide. The owner requested three GPT
planning threads, DeepSeek V4.1 Flash CHEAP implementation, a bug-review
round and one PR, and approved opening it after verification.

[M07](../../milestones/M07-automation-recovery.md), AUTO-06/10/13/16/18,
UI-17 and UC-10 apply. Start with a read-only Observer grant; preserve existing
identities and config. Keep local probe results distinct from successful
requests made by the chosen assistant. Generic remote MCP remains deferred.

## Integration and verification

1. Integrate the three local commits on `feature/mcp-discovery-and-setup`.
   The [website](mcp-discovery-website-2026-12-06.md) and
   [assistant skill](mcp-discovery-skill-2026-12-06.md) are integrated.
2. Check that the skill, desktop labels, supported client paths and public
   guide agree. Review the combined diff for functional and authorization bugs.
3. Run applicable UI, shell, contract, packaging and documentation checks.
   Use disposable profiles and identities on Windows; retain the owner's
   installed app and grants. Record vendor/account-dependent tests separately.
4. Open one PR when the combined local checks and review finish.

The website slice independently passed all 25 site unit tests and documentation
acceptance (371 Markdown files, 2,214 local links) on Windows.

Rollback: revert the feature commits together. Users can revoke the specific
client grant and remove the client-specific setup without touching other grants.

Next: integrate the desktop commit after its workstream qualifies, then review
all three together.
