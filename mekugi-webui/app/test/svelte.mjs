import { plugin } from "bun";
import { compileModule } from "svelte/compiler";

const typescript = new Bun.Transpiler({ loader: "ts" });
plugin({
  name: "svelte-client-runes",
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const js = typescript.transformSync(await Bun.file(path).text());
      const { js: compiled } = compileModule(js, { filename: path, generate: "client" });
      return { contents: compiled.code, loader: "js" };
    });
  },
});
