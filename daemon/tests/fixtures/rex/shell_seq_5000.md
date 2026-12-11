# shell_seq_5000
- Done (ok): [A] hello(api_revision 41) + session.bootstrap(event_scope=all, attach_session_ids=[]) | session.create {"label":"fx-seq5000","initial_windows":[{"layout":{"block":{"flavor":"com.superlogical.terminal.shell","options":{"cwd":"/"}}}}]} | session.attach session:01a26511-4b74-73f9-bc62-893fdae3af44 | data.connect(block block:01a26511-4b74-7591-890f-3704d868a935) -> GET /api/data, HELLO(ticket), WELCOME | write "seq 1 5000\n" -> {'bytes_written': 11}
- Exact bytes/commands: see the Done line; wire JSON is in shell_seq_5000.control.jsonl
- Expected: data stream holds the echoed command and 5000 numbered lines; no rex1 APC other than resize
- Observed: shell_seq_5000.control.jsonl: session_created x1, block_event:process_changed x2, client_connected x1, client_disconnected x1, session_view_changed x1, block_closed x1, session_destroyed x1 || shell_seq_5000.data.bin=30865 bytes, rex1 APC types=['resize']
