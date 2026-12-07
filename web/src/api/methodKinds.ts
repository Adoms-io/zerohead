/**
 * Every method of the client protocol is one of two kinds. A method that changes something is
 * never sent again after a lost connection or a lost answer, and when its answer is lost the app
 * says "may have been saved" and reloads what it shows. A method that only reads or sets up the
 * connection can simply be asked again. `methodKinds.test.ts` fails for a method in the generated
 * list that is in neither set, so a new method cannot be forgotten: someone has to decide.
 */

export const MUTATING_METHODS: ReadonlySet<string> = new Set([
  "devices.revoke",
  "companies.create",
  "companies.update",
  "projects.create",
  "projects.update",
  "agents.create",
  "agents.update",
  "agents.run_now",
  "agents.archive",
  "agents.restore",
  "agents.delete",
  "tasks.create",
  "tasks.update",
  "tasks.comment",
  "runs.cancel",
  "runs.mark_seen",
  "memory.write",
  "memory.delete",
  "memory.undo",
  "memory.approve",
  "memory.reject",
  "budgets.set",
  "budgets.delete",
  "budgets.acknowledge_fault",
  "usage.clear",
  "approvals.decide",
  "connectors.create",
  "connectors.update",
  "connectors.set_credential",
  "connectors.delete",
  // Talks to the connector's own service and records the call.
  "connectors.test",
  "connectors.set_tool_approval",
  "connectors.grant",
  "connectors.revoke",
  "push.subscribe",
  "push.unsubscribe",
  "push.test",
  "connect.refuse",
  "connect.allow",
  // Signing in sends a password, and a code is made once: neither is sent again by itself.
  "connect.account",
  "connect.pair_start",
  "connect.pair_cancel",
  "connect.remove_device",
  // A code is used once, and a rename or a removal is not sent again by itself.
  "remotes.add_by_code",
  "remotes.rename",
  "remotes.remove",
  // Connect and Disconnect change what zerohead adds to a tool; Install runs the vendor's installer.
  "harness.connect",
  "harness.disconnect",
  "harness.install",
  // Starts an update, which waits for the runs going; the mode is the owner's choice. Neither is
  // sent again by itself.
  "update.apply",
  "update.set_mode",
  // Composio mutations: setting/removing the key, connecting/disconnecting, or bumping a pinned version.
  "composio.set_key",
  "composio.remove_key",
  "composio.connect",
  "composio.disconnect",
  "composio.update_version",
  "composio.set_triggers",
  "triggers.create",
  "triggers.update",
  "triggers.delete",
]);

export const READING_METHODS: ReadonlySet<string> = new Set([
  "auth.login",
  "events.subscribe",
  "events.unsubscribe",
  "devices.list",
  "companies.list",
  "companies.get",
  "projects.list",
  "agents.list",
  "agents.get",
  "tasks.list",
  "tasks.get",
  "tasks.comments",
  "runs.list",
  "runs.get",
  "runs.log",
  "activity.list",
  "memory.list",
  "memory.read",
  "memory.search",
  "memory.changes",
  "memory.change_diff",
  "memory.proposals",
  "costs.summary",
  "costs.by_task",
  "budgets.list",
  "budgets.incidents",
  "usage.windows",
  "approvals.list",
  "approvals.get",
  "connectors.presets",
  "connectors.list",
  "connectors.grants",
  "connectors.calls",
  "push.public_key",
  "connect.status",
  "remotes.list",
  "harness.list",
  "harness.waiting",
  // Asks the site and records the answer: asking again is harmless.
  "update.status",
  "update.check",
  // Runs the program's --version and its sign-in status; changes nothing.
  "harness.check",
  // Composio read / check methods: safe to ask again.
  "composio.status",
  "composio.test_key",
  "composio.toolkits",
  "composio.accounts",
  "composio.toolkit_tools",
  "triggers.list",
  "triggers.types",
  "triggers.events",
]);

export function isMutatingMethod(method: string): boolean {
  return MUTATING_METHODS.has(method);
}
