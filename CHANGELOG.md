# ATP releases

## [0.5.0](docs/changelog/2026-12-26-v0.5.0-release.md) · 2026-12-26

- Redeem an invitation with `atp activate` after signing in, or enter it on the Hub login page. No manual grant is needed after successful redemption.
- Manage one-time invitations with `atp invite login`, `create`, `list`, `revoke` and `logout`. Management authorization is separate and lasts 10 minutes.
- See [the invitation guide](docs/invite.md) or run `atp skill invite`. Requires ATP Hub 0.3.0 or later.

## [0.4.0](docs/changelog/2026-12-26-release.md) · 2026-12-26

- Start with `atp login` to register or sign in to ATP Hub. Choose your default with `atp use local` or `atp use cloud`, or override it for one launch.
- Inspect CLI availability and local proxy status with `atp doctor`. Run `atp skill login` for the sign-in guide.
- Open `atp usage --html` to explore local daily usage and estimated API-equivalent cost.

[中文说明](README.zh-CN.md) · [Hub setup](docs/cloud.md) · [Pricing](docs/usage.md)
