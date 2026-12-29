import { plugin } from "bun";
import { compileModule } from "svelte/compiler";

const typescript = new Bun.Transpiler({ loader: "ts" });
plugin({
  name: "svelte-client-runes",
  setup(build) {
    build.onResolve({ filter: /\?url(?:&|$)/ }, ({ path }) => ({
      path,
      namespace: "asset-url",
    }));
    build.onLoad({ filter: /.*/, namespace: "asset-url" }, ({ path }) => ({
      contents: `export default ${JSON.stringify(path)};`,
      loader: "js",
    }));
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const js = typescript.transformSync(await Bun.file(path).text());
      const { js: compiled } = compileModule(js, { filename: path, generate: "client" });
      return { contents: compiled.code, loader: "js" };
    });
  },
});
