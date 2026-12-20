// Independent labels from the TypeScript checker. No SCIP or graph input.
const path = require("node:path");
const root = path.resolve(process.argv[2]);
const ts = require(require.resolve("typescript", { paths: [root] }));
const config = ts.readConfigFile(path.join(root, "tsconfig.json"), ts.sys.readFile);
if (config.error) throw Error(config.error.messageText);
const parsed = ts.parseJsonConfigFileContent(config.config, ts.sys, root);
if (parsed.errors.length) throw Error(parsed.errors[0].messageText);
const program = ts.createProgram(parsed.fileNames, parsed.options);
const checker = program.getTypeChecker();
const relative = f => path.relative(root, f.fileName).split(path.sep).join("/");
const inputs = new Set(parsed.fileNames.map(f => path.resolve(f)));
const data = new Map();
let total = 0;
function visit(node) {
  if (ts.isCallExpression(node) || ts.isNewExpression(node)) {
    ++total;
    const file = node.getSourceFile();
    const site = node.expression;
    const pos = ts.isPropertyAccessExpression(site) ? site.name : site;
    const line = file.getLineAndCharacterOfPosition(pos.getStart()).line + 1;
    const key = relative(file) + ":" + line;
    // Restrict to one call per line. The two extractors encode columns differently.
    if (data.has(key)) data.set(key, null);
    else {
      let target = null;
      const sig = checker.getResolvedSignature(node);
      const decl = sig && sig.declaration;
      if (decl && decl.body && (ts.isMethodDeclaration(decl) ||
          ts.isFunctionDeclaration(decl) || ts.isConstructorDeclaration(decl))) {
        const dst = decl.getSourceFile();
        if (inputs.has(path.resolve(dst.fileName)) && !dst.isDeclarationFile) {
          const lo = dst.getLineAndCharacterOfPosition(decl.getStart()).line + 1;
          target = relative(dst) + ":" + lo;
        }
      }
      data.set(key, target);
    }
  }
  ts.forEachChild(node, visit);
}
for (const file of program.getSourceFiles()) {
  if (inputs.has(path.resolve(file.fileName)) && !file.isDeclarationFile) visit(file);
}
console.log(JSON.stringify({
  compiler: ts.version,
  total,
  labels: Object.fromEntries([...data].filter(([, v]) => v)),
}));
