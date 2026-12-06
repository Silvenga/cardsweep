# cardsweep

A CLI to import marked SD cards into Immich, removing the originals after persistence.

Also stacks bursts/raws from Sony a7 III cameras using the written metadata.

![Demo](./docs/demo.webp)

## Prerequisites

### exiftool

Metadata is read using `exiftool`, which must be in PATH. Debian provides `exiftool` through the `libimage-exiftool-perl` package.

```bash
sudo apt install libimage-exiftool-perl
```

### Immich API Key

Generate an API key via `User Settings` -> `API Keys` -> `New API Key`. The following permissions are required:

```
asset.read
asset.update
asset.upload
stack.create
stack.read
stack.update
```

## Install

From source:

```bash
cargo install --locked --git https://github.com/Silvenga/cardsweep.git
```

## Usage

```
Import photos from marked SD cards into Immich

Usage: cardsweep [OPTIONS] [COMMAND]

Commands:
  import  Import all marked cards into Immich
  login   Persist login details
  logout  Remove persisted login details
  ls      List connected cards
  mark    Mark a card for automatic import
  unmark  Unmark a card for automatic import
  help    Print this message or the help of the given subcommand(s)

Options:
      --verbose  Enable Cardsweep debug logs
  -h, --help     Print help
  -V, --version  Print version
```
