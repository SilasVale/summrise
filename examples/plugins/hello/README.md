# Hello

A small native reference plugin for Summrise: an MCP server in one Rust source file, with no
dependencies beyond the Rust standard library. The hub starts it as a child process and speaks
newline-delimited JSON-RPC 2.0 over stdio.

This is an **example only**: the installer does not ship or install any plugin. Operator-installed
plugins may be any command the manifest names (a native binary or a script the operator trusts);
this example uses a native binary so the reference does not depend on a command host.

## Build it

From this directory, with a Rust toolchain on `PATH`:

```sh
rustc -O main.rs -o hello.exe
```

The manifest names `./hello.exe`, so that is the output name on every platform; on Linux/macOS the
same command produces an executable file named `hello.exe`. If you prefer another name, compile to
it and update `command` in `plugin.json` to match.

## Run it

Put these four lines in a file `ask.jsonl` (or pipe them on stdin):

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"greet","arguments":{"name":"Ada"}}}
```

Then run the server with the file as its standard input:

```sh
./hello.exe < ask.jsonl
```

Three JSON lines come back (initialize, tools/list, tools/call); the last one's content says
`hi, Ada!`. Diagnostics go to stderr, and EOF on stdin ends the process.

## Tools

| Tool | Arguments | Returns |
| --- | --- | --- |
| `hello.greet` | optional string `name` | `hi, name!`; `name` defaults to world |
| `hello.echo` | required string `text` | `text`, unchanged |

Inside the plugin the tools are `greet` and `echo`; the hub adds the `hello` namespace, so a device
advertises `hello.greet` and `hello.echo`. Both are read-only.

`HELLO_GREETING` is the manifest's env example; unset or empty, the greeting is `hi`.

## Install

Point `plugins.add` at this directory (an absolute path) from the local page. The manifest is
validated before anything spawns. **Installing a plugin runs its code with this machine's
permissions; install only code you trust.**
