# Marfa

[![@withmarfa/client on npm](https://img.shields.io/npm/v/%40withmarfa%2Fclient?label=%40withmarfa%2Fclient)](https://www.npmjs.com/package/@withmarfa/client)
[![Latest release](https://img.shields.io/github/v/release/withmarfa/marfa)](https://github.com/withmarfa/marfa/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/withmarfa/marfa/ci.yml?branch=main&event=push&label=CI)](https://github.com/withmarfa/marfa/actions/workflows/ci.yml?query=branch%3Amain)
[![License](https://img.shields.io/github/license/withmarfa/marfa)](./LICENSE)

> **Early project.** Marfa is at version 0.0.x. Things will change without notice, and nothing is stable yet.

Marfa is a home for your personal data that you run yourself. You keep your notes, tasks, reading and other records in one place, in a structure you choose, and any app, script or AI agent you trust can use them. As agents take on more of the typing, apps matter more as ways to look at and use your data than as places that hold it, so your data should not live inside one.

- **Your structure.** Define the kinds of things you keep and how they link. Marfa checks everything against them.
- **Open to every app.** Apps from WithMarfa use the same interface as anything you build.
- **Bring data in.** Connectors pull in data from other services, such as GitHub, Todoist, RSS, Readwise and Google Calendar. Their source is in [withmarfa/plugins](https://github.com/withmarfa/plugins), WithMarfa's repository for plugins.
- **Use it from anywhere.** A command-line tool, a [TypeScript SDK](./packages/client) and a [Swift SDK](https://github.com/withmarfa/marfa-swift), all built on one HTTP API.
- **Works offline.** Apps built on the Swift SDK keep a copy of the data they need on the device and send their changes when they can reach your instance again.
- **Open source.** Marfa is licensed under the [Apache License 2.0](./LICENSE). If you are interested, open an issue and say hello.

The documentation is at [docs.marfa.so](https://docs.marfa.so).

## How it fits together

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./assets/architecture-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="./assets/architecture-light.svg">
  <img alt="Native clients, which are apps built on the Swift SDK and the marfa CLI, embed the Rust core, which sends their requests and keeps a local working copy and a queue of writes for apps and folders. AI agents and the terminal use the CLI. Online clients, which are connectors and TypeScript scripts and apps, use the TypeScript SDK. Both reach the Marfa server through its HTTP API. The server is one owner's instance and keeps its data in a SQLite database and its files on disk." src="./assets/architecture-light.svg">
</picture>

One running Marfa server and its data is an **instance**, and it belongs to one person, its owner. It keeps everything in one SQLite database and a folder of files, so there is no database server to set up. Everything else runs outside the server and reaches it over its HTTP API, with a credential that reaches only the data it was given.

- **Native clients** embed the Rust core in [`core/`](./core). It sends their requests, and it can keep a local working copy of the data a client needs and a queue of its writes, so the client keeps working offline. The [Swift SDK](https://github.com/withmarfa/marfa-swift) and the `marfa` CLI are built on it. The Node binding in [`core/bindings/node`](./core/bindings/node) is what the contract's device fixtures drive; it is not published to npm. Most CLI commands, such as the ones scripts and AI agents run, go straight to the API; `marfa device` keeps a working copy, and `marfa folders` keeps a folder on your computer in step with the instance, one Markdown file for each note.
- **Online clients** send each request straight to the API, usually through the TypeScript SDK, [`@withmarfa/client`](./packages/client). The [connectors](https://github.com/withmarfa/plugins/tree/main/connectors) are built this way.

The instance is the source of truth. Clients never talk to each other, only to the instance, and the instance decides what happens when two of them change the same thing. [How Marfa works](https://docs.marfa.so/build/how-marfa-works) explains each part.

## Run your own instance

[![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/new/template/5z9-Ja?utm_medium=integration&utm_source=button&utm_campaign=marfa)

The Railway template creates the server and a volume for its data, and generates the server's secrets. Railway bills the service and its storage to your workspace. [Create a personal Marfa instance on Railway](./deploy/railway.md) has the steps, including claiming the instance.

To run Marfa on a computer you own, follow [Install on a Mac or Linux machine](https://docs.marfa.so/run/install). To run it in a container of your own, follow [Run Marfa on Railway or a server](https://docs.marfa.so/run/run-on-a-server).

## Try it locally

You need a Mac with Apple silicon, or Linux on x86_64 or arm64. Install the `marfa` command line and the `marfa-server` program from the latest release:

```bash
curl -fsSL https://raw.githubusercontent.com/withmarfa/marfa/main/scripts/install.sh | sh
```

The script checks the download against the release's checksums and, when the GitHub CLI (`gh`, 2.68 or later, signed in) or a recent `cosign` is installed, checks GitHub's proof that Marfa's release workflow made the release. `cosign` reads the proof from the release's own `marfa-<version>-checksums.txt.sigstore.json` file, which releases before 0.0.126 don't have, so the script refuses those unless `gh` checks them. A release whose proof doesn't hold isn't installed. Without either tool, the script says it couldn't check and prints the `gh attestation verify` command to run; set `MARFA_REQUIRE_PROOF=1` to refuse instead. It puts `marfa`, `marfa-server` and the tunnel connector `cloudflared` in `~/.local/bin`. If that folder isn't on your `PATH`, the script says how to add it. When it replaces programs of another release and has not already kept a set, it keeps them beside the new ones until `marfa server upgrade` has moved the server, which puts them back if the new release refuses the server's database. A set already kept stays.

Then set up a server that only this computer can reach:

```bash
marfa server install --access local
```

The server runs as a service: a launchd agent on a Mac, or a systemd service on Linux. It answers at the address the command prints, which is <http://localhost:8600> unless that port is taken. Its data and settings are in `~/marfa-server`. The server's two secrets are in `~/marfa-server/marfa.env`: keep a copy of that file somewhere safe, because the data needs them and they aren't stored anywhere else.

A new instance has no owner. The command prints a link that works once, for five minutes: open it and choose the owner's username and password. Claiming the owner signs you in and closes setup permanently. To get a new link, run `marfa server install` again. `marfa server status` shows whether the server is running and healthy, `marfa server uninstall` removes the service and keeps the data, and `marfa server install --help` lists the other ways to reach the server.

The [Quickstart](https://docs.marfa.so/quickstart) continues from here: it makes a key, and writes and reads your first note. To work on Marfa itself, read [`CONTRIBUTING.md`](./CONTRIBUTING.md).

## What is here

| Path                                     | What it is                                                                                                               |
| ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| [`@withmarfa/client`](./packages/client) | The TypeScript SDK, generated from `openapi.json`                                                                        |
| [`core/`](./core)                        | The Rust engine every native client embeds: a working copy, a queue, the `marfa` binary, and the Swift and Node bindings |
| [`conformance/`](./conformance)          | The contract: black-box fixtures and the written specification under `conformance/spec/`                                 |
| [`deploy/`](./deploy)                    | The container image and the Railway template's guide                                                                     |

## What is authoritative

The committed `openapi.json` and the contract in `conformance/` are what the server is held to. Where the server and either of them disagree, whichever is wrong is fixed.

- The contract: [`conformance/spec/`](./conformance/spec), with [`coverage.md`](./conformance/spec/coverage.md) naming the fixture behind every published operation.
- The vocabulary: [`GLOSSARY.md`](./GLOSSARY.md).
- Conventions and workflow: [`CONTRIBUTING.md`](./CONTRIBUTING.md) and [`AGENTS.md`](./AGENTS.md).
- The published HTTP surface: [`openapi.json`](./openapi.json), edited directly, with the server held to it in CI.
