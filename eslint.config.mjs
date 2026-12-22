import { defineConfig, globalIgnores } from "eslint/config";
import reactHooks from "eslint-plugin-react-hooks";
import tseslint from "typescript-eslint";

export default defineConfig([
  globalIgnores(["dist/**", "src-tauri/**"]),
  ...tseslint.configs.recommended,
  reactHooks.configs.flat["recommended-latest"],
]);
