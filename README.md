# tools

My personal tools and libraries.

## Layout

- `cli/mux`: the `mux` session manager for tmux and Rex (`mux-session-manager`, with `tmux-session-manager` kept as a compatibility command). See [cli/mux/README.md](cli/mux/README.md).
- `cli/redpill`: `redpill`, a native Rust Matrix digital-rain screensaver and display-off keep-awake CLI (with `matrix-nap` and `powernap` kept as compatibility commands). See [cli/redpill/README.md](cli/redpill/README.md).
- `lib/update`: `cli-update`, shared GitHub Releases install and self-update helpers.

## Install

```sh
# mux
curl -fsSL https://raw.githubusercontent.com/jdurand/tools/main/cli/mux/install-release.sh | sh

# redpill
curl -fsSL https://raw.githubusercontent.com/jdurand/tools/main/cli/redpill/install-release.sh | sh
```

`PREFIX` overrides `~/.local/bin`. Upgrade later with `mux update` or `redpill update`.

## Development

```sh
cd cli/mux      # or cd cli/redpill
make            # build
make test       # run tests
make check      # fmt and clippy (including lib/update)
```

Releases are managed by release-please; see `.cursor/skills/semver-release/SKILL.md`.
