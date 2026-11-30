// A real child transport. It has no product paths, credentials or native UI.
const mode = process.argv[2] || "ready";
const delay = Number(process.argv[3] || 0);
process.stdin.resume();
process.stdin.on("end", () => { if (mode !== "ignore-eof") process.exit(0); });
if (mode === "ignore-eof") { process.on("SIGTERM", () => {}); setInterval(() => {}, 1000); }
setTimeout(() => {
  if (/^exit-/.test(mode)) process.exit(Number(mode.slice(5)));
  if (mode === "partial") { process.stdout.write("rea"); setTimeout(() => process.stdout.write("dy\n"), 30); }
  else if (mode === "oversized") process.stdout.write("x".repeat(65));
  else if (mode === "invalid") process.stdout.write("ready-ish\n");
  else if (mode === "stderr") { process.stderr.write("e".repeat(10000)); process.stdout.write("ready\n"); }
  else if (mode !== "timeout") process.stdout.write("ready\n");
  if (mode === "crash") setTimeout(() => process.exit(12), 60);
}, delay);
