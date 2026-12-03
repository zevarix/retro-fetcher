import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const here = new URL(".", import.meta.url);
const output = await build({
  absWorkingDir: fileURLToPath(here),
  entryPoints: ["viewer.mjs"],
  bundle: true,
  write: false,
  minify: true,
  format: "esm",
  target: "esnext",
  loader: { ".wasm": "binary" },
  plugins: [{
    name: "perspective-worker-source",
    setup(build) {
      build.onLoad({ filter: /perspective-server\.worker\.js$/ }, async ({ path }) => ({
        contents: await readFile(path, "utf8"),
        loader: "text",
      }));
    },
  }],
  legalComments: "inline",
  outfile: "dist/viewer.js",
});

const script = output.outputFiles[0].text.replace(/<\/script/gi, "<\\/script");
const digest = createHash("sha256").update(script).digest("base64");
const template = await readFile(new URL("viewer.html", here), "utf8");
const html = template.replace("SCRIPT_HASH", digest).replace("VIEWER_SCRIPT", () => script);
const dist = new URL("dist/", here);
await mkdir(dist, { recursive: true });
await writeFile(new URL("results-viewer.html", dist), html);
console.log("Built dist/results-viewer.html");
