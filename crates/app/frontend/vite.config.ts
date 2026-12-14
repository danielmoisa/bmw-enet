import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// base: "./" so assets resolve under Tauri's custom protocol.
export default defineConfig({
  base: "./",
  plugins: [react()],
});
