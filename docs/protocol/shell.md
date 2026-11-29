# Terminal (`shell.*`)

A paired computer can open a command line on another one, over the same encrypted link as everything else (no SSH server, no extra port). The CLI front end is `noddy ssh <computer>`.

## Who may

The computer being reached advertises `shell.host` only when it can host terminals, and accepts `shell.start` only from a peer whose **`shell`** toggle is on. The toggle is **off by default** and is set per paired computer ("Let this computer open a terminal on me"). Turning it off ends any terminal that peer has open. The terminal runs with the rights of the account that runs Noddy.

## Messages

| Type | Direction | Body | Notes |
|---|---|---|---|
| `shell.start` | client → host | `ShellSize {cols, rows}` | RPC. `Denied` unless the toggle is on. One terminal per peer. |
| `shell.input` | client → host | `ShellData {data}` | Raw bytes, at most 16 KiB. |
| `shell.resize` | client → host | `ShellSize` | 10–500 columns, 2–300 rows. |
| `shell.stop` | client → host | – | Closes the terminal. |
| `shell.output` | host → client | `ShellData` | What the terminal printed (VT sequences included). |
| `shell.exit` | host → client | `ShellExit {code}` | The terminal ended. |

A host ends a peer's terminal when the peer is unpaired, goes offline, or the link drops. Windows hosts use ConPTY with PowerShell (falling back to `cmd.exe`); other hosts answer `shell.start` with an error for now.
