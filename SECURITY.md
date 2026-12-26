# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in Soul-SG for PC, please contact the maintainer (**Shravan Ghogare**) privately before publishing details publicly.

## Security Notes

- Do **not** include secrets, OAuth client secrets, or personal tokens in source commits or issue reports.
- Local configuration files such as `app/.env.local` are excluded via `.gitignore`.
- Locally distributed Windows binaries are currently **unsigned** (`NotSigned`). Always verify the provided SHA-256 checksums before executing installers or binaries.
