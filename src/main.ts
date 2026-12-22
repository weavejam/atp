import { config } from "./config";
import { startServer } from "./server";

const server = startServer();
console.log(
  `copilot-claude-bridge on http://${server.hostname}:${server.port} -> ${config.upstream} ` +
    `(${config.staticToken ? "static token" : `gh ${config.ghUser || "active account"}`}) map=${JSON.stringify(config.models)}`,
);
const stop = () => { server.stop(true); process.exit(0); };
process.on("SIGINT", stop);
process.on("SIGTERM", stop);
