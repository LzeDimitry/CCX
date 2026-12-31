<div align="center">

![CCX — Codex and OpenCode terminal workspace](docs/orbit.svg)

**Find a conversation, check your limits, and pick up where you left off.**

[![Rust CI](https://github.com/LzeDimitry/CCX/actions/workflows/check.yml/badge.svg)](https://github.com/LzeDimitry/CCX/actions/workflows/check.yml)
![Linux](https://img.shields.io/badge/Linux-TrueColor-83f3df?labelColor=302853)
![Rust](https://img.shields.io/badge/Rust-2024-ff95c8?labelColor=302853)

[Install](#install)　·　[Keyboard shortcuts](#keyboard-shortcuts)　·　[Profiles](#profiles)　·　[Mobile access](docs/MANUAL.md#phone)　·　[Manual (Ukrainian)](docs/MANUAL.md)

</div>

CCX brings your local Codex and OpenCode conversations into one searchable list. See which agents are working, check the model and project directory, then press <kbd>Enter</kbd> to resume a chat.

![Terminal preview showing usage limits by profile alongside running, open and saved conversations](docs/preview.svg)

<sub>Illustration with sample data. Each Codex profile has its own color and symbol.</sub>

## Install

On Linux, open a terminal with Git and Bash and run

```bash
git clone https://github.com/LzeDimitry/CCX.git
cd CCX
bash install.sh
```

On Debian, Ubuntu, Arch and Fedora, the installer offers to install missing dependencies, Kitty and keyring tools. Choose Codex, OpenCode or both.

Launch CCX with

```bash
~/.local/bin/ccx
```

Sign in to [Codex](https://github.com/openai/codex) or [OpenCode](https://opencode.ai/) on this machine to work with your chats.

## Keyboard shortcuts

Press <kbd>Space</kbd> to open the map, <kbd>Esc</kbd> to go back or <kbd>?</kbd> for help.

| On the map | Try it |
| :--- | :--- |
| <kbd>1</kbd> Conversations | Press <kbd>/</kbd> to search by title. Select a chat with the arrow keys and press <kbd>Enter</kbd>. |
| <kbd>2</kbd> Planner | Press <kbd>N</kbd> to add a task and <kbd>P</kbd> to set its priority. |
| <kbd>3</kbd> Assistant | Open local reports to review recent inactive agents. |
| <kbd>4</kbd> Scenes | Explore Sakura or Pulsar. Press <kbd>F</kbd> for full screen. |
| <kbd>5</kbd> Controls | Use the arrow keys to customize the scene and map independently. |

## Profiles

Track limits for up to **eight Codex profiles** and work across accounts in parallel.

To continue a conversation under another profile, wait for the current reply to finish. Choose the destination account with <kbd>C</kbd>, then press <kbd>X</kbd> on the chat. CCX copies the text context and keeps the original conversation intact. Long histories may be shortened.

> [!IMPORTANT]
> Check that the destination profile is allowed to receive the conversation text. The online assistant sends data to its provider. Choose **Reports** for local analysis.

---

[Setup guide (Ukrainian)](docs/MANUAL.md)　·　[Troubleshooting (Ukrainian)](docs/MANUAL.md#help)　·　[Report an issue](https://github.com/LzeDimitry/CCX/issues)
