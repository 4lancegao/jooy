//! Built-in templates & `AGENTS.md` generator (`M1-T05`).
//!
//! Includes:
//! - `react-vite` (`react-vite-shadcn`): React 19 + TypeScript + Vite + Tailwind CSS scaffold
//! - `nextjs` (`nextjs-fullstack`): Next.js App Router + TypeScript fullstack scaffold
//! - `minimal-node`: Zero-dependency Node HTTP dev server (instant 50ms boot for offline & CI E2E tests!)

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::manifest::{AppManifest, ShorthandCommands};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub description: String,
}

pub fn builtin_templates() -> Vec<TemplateInfo> {
    vec![
        TemplateInfo {
            id: "react-vite".to_owned(),
            name: "React + Vite + Tailwind".to_owned(),
            domain: "general".to_owned(),
            description:
                "Fast client/SPA scaffold with React 19, TypeScript, Vite, and Tailwind CSS."
                    .to_owned(),
        },
        TemplateInfo {
            id: "nextjs".to_owned(),
            name: "Next.js App Router Fullstack".to_owned(),
            domain: "fullstack".to_owned(),
            description:
                "SSR & API routes scaffold ready for fullstack and e-commerce storefronts."
                    .to_owned(),
        },
        TemplateInfo {
            id: "minimal-node".to_owned(),
            name: "Minimal Zero-Dependency Node Web".to_owned(),
            domain: "starter".to_owned(),
            description:
                "Zero-npm-install pure Node.js HTTP server for instant local & air-gapped testing."
                    .to_owned(),
        },
    ]
}

/// Materializes a built-in template into `app_dir`, writing `.jooy/app.toml` and `AGENTS.md`.
pub fn scaffold_template(
    template_id: &str,
    app_id: &str,
    app_name: &str,
    app_dir: &Path,
) -> Result<AppManifest> {
    std::fs::create_dir_all(app_dir)
        .with_context(|| format!("create app directory {}", app_dir.display()))?;

    let normalized_id = match template_id {
        "react-vite" | "react-vite-shadcn" => "react-vite",
        "nextjs" | "nextjs-fullstack" => "nextjs",
        "minimal-node" => "minimal-node",
        other => bail!(
            "UNKNOWN_TEMPLATE: unknown template '{other}' (available: react-vite, nextjs, minimal-node)"
        ),
    };

    let commands = match normalized_id {
        "react-vite" => {
            write_react_vite_files(app_dir, app_name)?;
            ShorthandCommands {
                install: Some("pnpm install".to_owned()),
                dev: Some("pnpm run dev".to_owned()),
                build: Some("pnpm run build".to_owned()),
            }
        }
        "nextjs" => {
            write_nextjs_files(app_dir, app_name)?;
            ShorthandCommands {
                install: Some("pnpm install".to_owned()),
                dev: Some("pnpm run dev".to_owned()),
                build: Some("pnpm run build".to_owned()),
            }
        }
        "minimal-node" => {
            write_minimal_node_files(app_dir, app_name)?;
            ShorthandCommands {
                install: None,
                dev: Some("node server.mjs".to_owned()),
                build: Some("node --check server.mjs".to_owned()),
            }
        }
        _ => unreachable!(),
    };

    let manifest = AppManifest {
        schema_version: 1,
        id: app_id.to_owned(),
        name: Some(app_name.to_owned()),
        template: normalized_id.to_owned(),
        pack: None,
        modules: Vec::new(),
        rules: vec!["AGENTS.md".to_owned()],
        commands: Some(commands),
        services: Vec::new(),
        hooks: Default::default(),
        env: Default::default(),
        webhooks: Vec::new(),
    };
    manifest.save_to_app_dir(app_dir)?;
    write_agents_md(app_dir, app_name, normalized_id)?;

    Ok(manifest)
}

fn write_agents_md(app_dir: &Path, app_name: &str, template_id: &str) -> Result<()> {
    let content = format!(
        "# AGENTS.md — {app_name}\n\n\
         Managed by **Jooy** (`template = {template_id}`).\n\n\
         ## Rules for AI Coding Agents\n\
         1. Keep code modular, strictly typed, and free of hardcoded secrets (`sk_live_*`, `sk_test_*`, `whsec_*` must NEVER enter client bundles).\n\
         2. Respect the `PORT` environment variable injected by Jooy's service runner and install packages via `jooy_deps_add` / `deps_add`.\n\
         3. After modifying UI or API files, run `jooy_problems_check` (`problems_check`) and `jooy_logs_read` (`logs_read`, `level: \"error\"`), then inspect `jooy_preview_snapshot` (`preview_snapshot`) to verify zero compile or runtime errors.\n\
         4. Cap automatic self-repair retries at **3 attempts** per distinct diagnostic error to avoid infinite edit loops.\n\
         5. For e-commerce or monetary logic, store all prices in integer minor units (cents), validate line-item totals server-side, verify webhook signatures idempotently, and include `<script type=\"application/ld+json\">` `Product` metadata on product pages.\n"
    );
    std::fs::write(app_dir.join("AGENTS.md"), content)?;
    Ok(())
}

fn write_minimal_node_files(app_dir: &Path, app_name: &str) -> Result<()> {
    let pkg = serde_json::json!({
        "name": app_name,
        "version": "0.1.0",
        "private": true,
        "type": "module",
        "scripts": {
            "dev": "node server.mjs",
            "build": "node --check server.mjs"
        }
    });
    std::fs::write(
        app_dir.join("package.json"),
        serde_json::to_string_pretty(&pkg)?,
    )?;

    let server_js = format!(
        r#"import http from "node:http";

const port = Number(process.env.PORT || 32100);
const title = {title:?};

const server = http.createServer((req, res) => {{
  if (req.url === "/health") {{
    res.writeHead(200, {{ "content-type": "application/json" }});
    res.end(JSON.stringify({{ status: "ok", app: title }}));
    return;
  }}
  res.writeHead(200, {{ "content-type": "text/html; charset=utf-8" }});
  res.end(`<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <title>${{title}}</title>
    <style>
      body {{ font-family: system-ui, sans-serif; background: #0f172a; color: #f8fafc; padding: 3rem; }}
      .card {{ max-width: 640px; border: 1px solid #334155; border-radius: 12px; padding: 2rem; background: #1e293b; }}
    </style>
  </head>
  <body>
    <main class="card" data-jooy-loc="server.mjs:21:5">
      <h1 data-jooy-loc="server.mjs:22:7">${{title}}</h1>
      <p>Running live inside Jooy Preview.</p>
    </main>
  </body>
</html>`);
}});

server.listen(port, "127.0.0.1", () => {{
  console.log(`Jooy app '${{title}}' listening on http://127.0.0.1:${{port}}`);
}});
"#,
        title = app_name
    );
    std::fs::write(app_dir.join("server.mjs"), server_js)?;
    Ok(())
}

fn write_react_vite_files(app_dir: &Path, app_name: &str) -> Result<()> {
    std::fs::create_dir_all(app_dir.join("src"))?;
    let pkg = serde_json::json!({
        "name": app_name,
        "private": true,
        "version": "0.1.0",
        "type": "module",
        "scripts": {
            "dev": "vite --host 127.0.0.1",
            "build": "tsc --noEmit && vite build"
        },
        "dependencies": {
            "react": "^19.0.0",
            "react-dom": "^19.0.0"
        },
        "devDependencies": {
            "@types/react": "^19.0.10",
            "@types/react-dom": "^19.0.4",
            "@vitejs/plugin-react": "^4.3.4",
            "typescript": "^5.8.2",
            "vite": "^6.2.0"
        }
    });
    std::fs::write(
        app_dir.join("package.json"),
        serde_json::to_string_pretty(&pkg)?,
    )?;

    let tsconfig = serde_json::json!({
        "compilerOptions": {
            "target": "ES2022",
            "lib": ["ES2023", "DOM", "DOM.Iterable"],
            "module": "ESNext",
            "moduleResolution": "Bundler",
            "jsx": "react-jsx",
            "strict": true,
            "noEmit": true,
            "skipLibCheck": true
        },
        "include": ["src"]
    });
    std::fs::write(
        app_dir.join("tsconfig.json"),
        serde_json::to_string_pretty(&tsconfig)?,
    )?;

    std::fs::write(
        app_dir.join("vite.config.ts"),
        "import { defineConfig } from 'vite';\nimport react from '@vitejs/plugin-react';\n\nexport default defineConfig({\n  plugins: [react()],\n  server: { host: '127.0.0.1', port: Number(process.env.PORT || 5173), strictPort: true },\n});\n",
    )?;
    std::fs::write(
        app_dir.join("index.html"),
        format!(
            "<!doctype html>\n<html lang=\"en\">\n  <head><meta charset=\"UTF-8\" /><title>{app_name}</title></head>\n  <body><div id=\"root\"></div><script type=\"module\" src=\"/src/main.tsx\"></script></body>\n</html>\n"
        ),
    )?;
    std::fs::write(
        app_dir.join("src/main.tsx"),
        "import { StrictMode } from 'react';\nimport { createRoot } from 'react-dom/client';\nimport App from './App';\n\ncreateRoot(document.getElementById('root')!).render(<StrictMode><App /></StrictMode>);\n",
    )?;
    std::fs::write(
        app_dir.join("src/App.tsx"),
        format!(
            "export default function App() {{\n  return (\n    <main data-jooy-loc=\"src/App.tsx:3:5\" style={{{{ fontFamily: 'system-ui, sans-serif', padding: '2rem' }}}}>\n      <h1>{app_name}</h1>\n      <p>Edit <code>src/App.tsx</code> to start building.</p>\n    </main>\n  );\n}}\n"
        ),
    )?;
    Ok(())
}

fn write_nextjs_files(app_dir: &Path, app_name: &str) -> Result<()> {
    std::fs::create_dir_all(app_dir.join("app"))?;
    let pkg = serde_json::json!({
        "name": app_name,
        "private": true,
        "version": "0.1.0",
        "scripts": {
            "dev": "next dev --hostname 127.0.0.1",
            "build": "next build"
        },
        "dependencies": {
            "next": "^15.2.0",
            "react": "^19.0.0",
            "react-dom": "^19.0.0"
        },
        "devDependencies": {
            "@types/node": "^22.14.0",
            "@types/react": "^19.0.10",
            "typescript": "^5.8.2"
        }
    });
    std::fs::write(
        app_dir.join("package.json"),
        serde_json::to_string_pretty(&pkg)?,
    )?;
    std::fs::write(
        app_dir.join("app/layout.tsx"),
        "export default function RootLayout({ children }: { children: React.ReactNode }) {\n  return <html lang=\"en\"><body>{children}</body></html>;\n}\n",
    )?;
    std::fs::write(
        app_dir.join("app/page.tsx"),
        format!(
            "export default function HomePage() {{\n  return <main data-jooy-loc=\"app/page.tsx:2:10\"><h1>{app_name}</h1></main>;\n}}\n"
        ),
    )?;
    Ok(())
}
