# tools

Jim Durand's personal CLI tools and the shared libraries they use.

## Layout

- `cli/mux`: the `mux` session manager for tmux and Rex (`mux-session-manager`, with `tmux-session-manager` kept as a compatibility command). See [cli/mux/README.md](cli/mux/README.md).
- `lib/update`: `cli-update`, shared GitHub Releases install and self-update helpers.

## Install mux

```sh
curl -fsSL https://raw.githubusercontent.com/jdurand/tools/main/cli/mux/install-release.sh | sh
```

`PREFIX` overrides `~/.local/bin`. Upgrade later with `mux update`.

## Development

```sh
cd cli/mux
make        # build
make test   # run the mux tests
make check  # fmt and clippy for mux and lib/update
```

Releases are managed by release-please; see `cli/mux/README.md` and `.cursor/skills/semver-release/SKILL.md`.
