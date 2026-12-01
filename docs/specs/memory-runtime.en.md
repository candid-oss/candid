# Pi memory runs

[中文](memory-runtime.md)

**Status**. The core and app can start a real, one-shot Pi run from a private ticket. Production batch selection and publication are pending.

## Execution and authorization

Trusted core code calls `Core::offer_pi_memory` with the run ID, attempt, input revision, sources, lease, budget, tools, authorized model and endpoint, and a `MemoryBackend`. The app calls `PiAgent.startMemory(ticket:)` to consume the single-use ticket over the private Unix socket. The bearer expires when the attempt ends. The bearer can reach the memory tools for this attempt and the Pi model gateway. Conversation tools, MCP, the event feed, and local administration are outside its scope.

The app uses the current Pi RPC arguments with a private working directory, HOME, temporary directory, and agent configuration directory. The core embeds the private skill and Pi receives only the granted memory tools. Its first action is to call `pv_memory_batch`. Skill output, tool payloads, and process logs stay out of the app's chat history. Background attempts start with low priority. The app checks the run when it receives core events and stops at the lease or wall-clock deadline. It closes Pi's input, sends TERM or KILL if needed, and removes the private directory. A memory attempt never restarts Pi automatically.

The core rechecks the lease, inputs, sources, organization setting, power policy, and model configuration before and after each model request and before each tool call. The model uses the existing `summary` role. An on-device model attested by trusted core code must use a loopback endpoint with a direct connection and redirects disabled. Remote execution additionally requires explicit permission for every source and the model, and uses HTTPS. The runtime checks the configured provider, model ID, and endpoint against the grant. The core uses the key synced from the app’s Keychain. Pi never receives the provider key.

## Budgets and final state

Each batch caps model calls, tool calls, model request bytes, and model output tokens. Counters carry across attempts for the batch. Each attempt permits one in-flight model request. Before dispatch, the core reserves usage within the role limit, remaining batch budget, and the existing daily spend guardrail. Missing usage retains the reservation and ends the attempt. Cancellation and revocation immediately remove access to tools and the model gateway. A late response still settles reported usage, and its output is withheld from Pi.

The `MemoryBackend` supplies the input projection and staging, rechecks exact evidence, commits publication atomically, and discards abandoned staging. The attempt finishes successfully upon receipt of a backend publication result. Cancellation, timeout, revocation, and errors discard staging for that attempt. The app can look up status, usage, and a compact receipt for the current or most recent run by its ID and attempt. The core hides a cached success receipt when source permissions change.

## Pending work

- I1b supplies production batch selection, durable staging, atomic publication, crash recovery, and durable receipts. The current real-process path uses a synthetic backend in tests.
- Production events, durable batch usage across service restarts, job CPU baselines, deliverables, and external background runners are pending. [I2 handoff plan](../plans/i2-runtime-preflight.md)
