// Background commerce queue & reservation worker (`kind = "worker"`).
const apiOrigin = process.env.JOOY_SERVICE_API_URL || "http://127.0.0.1:3101";
console.log(`[commerce-worker] Connected to upstream API ${apiOrigin}`);

const timer = setInterval(async () => {
  try {
    await fetch(`${apiOrigin}/health`);
  } catch {
    // Transient upstream restart during snapshot restore
  }
}, 15_000);

process.on("SIGTERM", () => {
  clearInterval(timer);
  process.exit(0);
});
process.on("SIGINT", () => {
  clearInterval(timer);
  process.exit(0);
});
