// Use SpannerCG's public local writer API. No registry, serving or network calls.
const path = require("node:path");
const [source, action, scip] = process.argv.slice(2);
const { CodeGraph } = require(path.join(source, "dist", "index.js"));
async function main() {
  if (!["index", "sync"].includes(action)) throw Error("expected index or sync");
  const cold = action === "index";
  const graph = await (cold ? CodeGraph.init(process.cwd()) : CodeGraph.open(process.cwd()));
  try {
    const options = scip ? { scipIndexPath: scip } : {};
    const result = await (cold ? graph.indexAll(options) : graph.sync(options));
    if (result.success === false || result.filesErrored > 0) throw Error(JSON.stringify(result.errors));
    console.log(JSON.stringify(result));
  } finally {
    graph.close();
  }
}
main().catch(error => {console.error(error);process.exitCode=1;});
