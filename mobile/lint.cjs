// CI and Lefthook share this gate. Print every diagnostic, including advice.
const { ESLint } = require("eslint");

function blocksCommit({ severity, ruleId }) {
  return severity !== 1 || ruleId !== "natsu-a11y/no-fixed-height-text-container";
}

async function lint(files) {
  const eslint = new ESLint({ warnIgnored: !files.length });
  const results = await eslint.lintFiles(files.length ? files : ["src"]);
  const formatter = await eslint.loadFormatter("stylish");
  process.stdout.write(formatter.format(results));
  if (results.some(({ messages }) => messages.some(blocksCommit))) process.exitCode = 1;
}

module.exports = { blocksCommit };
if (require.main === module) {
  lint(process.argv.slice(2)).catch((error) => {
    console.error(error);
    process.exitCode = 2;
  });
}
