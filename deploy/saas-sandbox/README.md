# Jooy Multi-Workspace & Per-Tenant SaaS Sandbox Reference (`M6-T06`)

Jooy supports two enterprise integration tiers (`ADR-011`):

1. **Trusted Multi-Workspace Loopback Daemon (`ScopedToken` + `@jooy/sdk`)**
   - For single-organization developer workstations, CI runners, or co-located trusted agents sharing one host OS user.
   - Start the daemon with HTTP enabled:
     ```bash
     jooy daemon --foreground --http 127.0.0.1:7777
     ```
   - Mint workspace-scoped HTTP Bearer tokens (bound to one `workspace_root`, optional `allowed_toolsets`, and `sandbox` vs `live` profile ceiling):
     ```bash
     jooy --json token create \
       --label "merchant-alpha" \
       --workspace /srv/jooy/tenants/alpha \
       --toolsets default,files,integrations \
       --profile sandbox
     ```
   - Drive the tenant workspace programmatically via `@jooy/sdk` (`packages/sdk`) or OpenRPC (`docs/reference/openrpc.json`). Cross-workspace access, `live` profile escalation, `/mcp` mount access, and `token.*` administration are strictly rejected with HTTP `403 Forbidden`.

2. **Untrusted Multi-Tenant SaaS Hosting (Container / Firecracker MicroVM per Tenant)**
   - Because AI-built applications execute arbitrary Node.js dev servers and build scripts, untrusted public SaaS tenants **must** run inside an isolated Linux container (`docker-compose.tenant.yml`, `cap_drop: [ALL]`, `no-new-privileges`, cgroup CPU/PID/RAM limits) or Firecracker microVM (`firecracker-vm.json`).
   - Your SaaS control plane routes each authenticated merchant session to that tenant's dedicated `jooy` sandbox endpoint using `@jooy/sdk`.
