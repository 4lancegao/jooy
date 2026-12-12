import type { ProtocolVersion, SystemInfoResult } from "./generated/bindings";

const M0_PROTOCOL: ProtocolVersion = { major: 1, minor: 0 };

export function App() {
  const placeholderInfo: Pick<SystemInfoResult, "version" | "protocol"> = {
    version: "0.1.0",
    protocol: M0_PROTOCOL,
  };

  return (
    <main style={{ fontFamily: "system-ui, sans-serif", padding: "2rem" }}>
      <h1>Jooy Desktop (M0 Foundation)</h1>
      <p>
        Engine v{placeholderInfo.version} · Wire Protocol {placeholderInfo.protocol.major}.
        {placeholderInfo.protocol.minor}
      </p>
    </main>
  );
}
