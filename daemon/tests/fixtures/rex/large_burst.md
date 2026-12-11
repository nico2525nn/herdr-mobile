# large_burst
- Done (ok): [A] hello(api_revision 41) + session.bootstrap(event_scope=all, attach_session_ids=[]) | session.create {"label":"fx-burst","initial_windows":[{"layout":{"block":{"flavor":"com.superlogical.terminal.shell","options":{"cwd":"/"}}}}]} | session.attach session:01a26512-a26b-7608-ad40-f840359260ac | data.connect(block block:01a26512-a26b-7744-bc48-dced0194f925) -> GET /api/data, HELLO(ticket), WELCOME | write "seq 1 200000\n" -> {'bytes_written': 13}
- Exact bytes/commands: see the Done line; wire JSON is in large_burst.control.jsonl
- Expected: data stream of 200000 lines; truncated copy keeps the first 1 MiB
- Observed: large_burst.control.jsonl: session_created x1, block_event:process_changed x2, client_connected x1, client_disconnected x1, session_view_changed x1, block_closed x1, session_destroyed x1 || full stream=1490869 bytes; large_burst.data.bin truncated to first 1048576 bytes
