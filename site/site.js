const metrics = {
  repairs:{
    title:'SWE-bench Pro · qutebrowser',max:10,
    bars:[['GPT-6 Luna',8,'8 / 10'],['GPT-6 Luna + Memento',8,'8 / 10',true]],
    finding:'The same eight fixes passed',
    method:'We gave Luna one Memento answer per issue. It solved the same eight of ten fresh issues as Luna alone. Two earlier runs each lost a different fix. The report includes both losses and the targeted retest.',
    page:'repairs.html',link:'Issue results'
  },
  tokens:{
    title:'Early tool-output tokens',max:300000,
    bars:[['Recorded Codex · 120 reads',294711,'294,711'],['Memento · 120 reads',72934,'72,934',true],['Memento · 30 ask calls',31036,'31,036',true]],
    finding:'89.5% fewer tokens in early retrieval',
    method:'On a separate 30-task SWE-bench Pro replay, one ask per issue returned 31,036 tokens. Four lookups per issue saved 75.3% at equal read count. These figures exclude the rest of the session. We did not measure total tokens for the Luna repairs.',
    page:'exploration.html#holdout',link:'Retrieval results'
  },
  paths:{
    title:'Pre-existing edited files found',max:108,
    bars:[['Recorded Codex · 120 reads',97,'97 / 108'],['Memento · 120 reads',102,'102 / 108',true],['Memento · 30 ask calls',99,'99 / 108',true]],
    finding:'Five more files from a single ask',
    method:'Across 30 replayed tasks, the revised ranker kept all 94 paths the previous version found and added five. A mention in a file listing counts. The patch quality test separately checks whether the model solved the issue.',
    page:'exploration.html#holdout',link:'File coverage'
  },
  calls:{
    title:'TypeScript call target recall',max:100,
    bars:[['SQLiteCG',88.87,'88.87%'],['Memento',85.71,'85.71%',true],['SQLiteCG + SCIP',90.10,'90.10%'],['Memento + SCIP',93.94,'93.94%',true]],
    finding:'4,337 correct targets from 4,338 predictions',
    method:'We compared both indexers with the TypeScript checker on 4,617 eligible call lines in one development repository. Memento trailed on syntax alone. With the same compiler index it reached 99.98% precision and 93.94% recall.',
    page:'methods.html#call-target-accuracy',link:'Detailed results'
  },
  speed:{
    title:'Time to refresh after one edit',max:840,
    bars:[['SQLiteCG 0.1.22',832.96,'832.96 ms'],['Memento 0.3.0',85.71,'85.71 ms',true]],
    finding:'One changed file, one file parsed',
    method:'Median of three local CLI runs per tool after appending one function to the same TypeScript file. The repository contained 683 tracked paths. Cold indexing took 2.43 s versus 6.74 s. Timings exclude compiler passes and S3.',
    page:'methods.html#native-indexing',link:'Detailed results'
  },
  search:{
    title:'CoSQA · recall at 10',max:100,
    bars:[['Lexical retrieval',64,'64.0%'],['With Potion Code v2',75.2,'75.2%',true]],
    finding:'56 more questions with a top-ten hit',
    method:'On a 500-question test split with 6,267 candidate snippets, adding the local model increased top-ten hits from 320 to 376. This evaluates code snippets in isolation. The tasks have no cross-project graph.',
    page:'methods.html#code-search',link:'Detailed results'
  },
  scale:{
    title:'Warm query latency · p95',max:32,
    bars:[['Exact key',.231,'0.231 ms',true],['Distinctive search',.297,'0.297 ms',true],['Broad search',31.478,'31.478 ms',true]],
    finding:'100,000 memories across 2,000 projects',
    method:'One local SQLite view restored synthetic decisions from 100 teams in 5.95 seconds. Broad queries matched 10% of the collection. A separate burst exercised eight processes. Production S3 and 2,000 concurrent engineers remain untested.',
    page:'methods.html#scale-and-correctness',link:'Detailed results'
  }
};
function metric(name) {
  const m = metrics[name];
  for (const tab of document.querySelectorAll('#choices button')) {
    tab.setAttribute('aria-pressed',String(tab.dataset.show===name));
  }
  const chart = document.getElementById('chart');
  chart.innerHTML = `<p class="measure">`+m.title+'</p>';
  for(const [label,value,detail,highlight] of m.bars) {
    const row = document.createElement('div');
    row.innerHTML=`<div class="bar"><span>`+label+`</span><span>`+detail+`</span></div>
      <div class="track" aria-hidden="true"><i class="`+(highlight?'winner':'')+`" style="width:`+(100*value/m.max)+`%"></i></div>`;
    chart.append(row);
  }
  document.getElementById('finding').textContent=m.finding;
  document.getElementById('method').textContent=m.method;
  document.getElementById('data').href=m.page;
  document.getElementById('data').textContent=m.link;
}
document.querySelectorAll('[data-show]').forEach(btn=>btn.addEventListener('click',()=>metric(btn.dataset.show)));
metric('repairs');
const cmds={
  ask:`<div class="prompt">$ memento ask "How does authentication work?"</div><p>Checkout must reject expired sessions before checking account access. <span class="file">[#3 identity auth.policy ADR-17]</span></p><p><b>#1 checkout</b> function authenticate <span class="file">gateway.ts:2-4</span> | export function authenticate(request: Request) { return verifySession(request.cookies.session); }</p><p>#1 &gt;calls <span class="file">[inferred checkout:gateway.ts:3:10]</span> <b>#2 identity</b> function verifySession <span class="file">session.ts:1-3</span> | export function verifySession(token: string) { return checkAudience(token) &amp;&amp; !isExpired(token); }</p>`,
  remember:`<div class="prompt">$ cd ../identity
$ memento remember "Checkout must reject expired sessions before checking account access." --key auth.policy --source ADR-17</div><p><span class="file">Receipt · abbreviated</span>
{
  "ids": ["f1d885b16a97…"],
  "replay": false,
  "revision": 1
}</p>`,
  status:`<div class="prompt">$ memento status</div><p><span class="file">Project relationships · excerpt</span>
{
  "project": "<b>checkout</b>",
  "team": "orders",
  "related": [{
    "project": "<b>identity</b>",
    "reason": "import",
    "strength": 6.5
  }]
}</p>`
};
function command(name) {
  document.querySelectorAll('[data-cmd]').forEach(el=>el.setAttribute('aria-pressed',String(el.dataset.cmd===name)));
  document.getElementById('example').innerHTML=cmds[name];
}
document.querySelectorAll('[data-cmd]').forEach(btn=>btn.addEventListener('click',()=>command(btn.dataset.cmd)));
command('ask');
let timer;
document.getElementById('copy').addEventListener('click',async e=>{
  const button=e.currentTarget,block=document.getElementById('snippet');
  clearTimeout(timer);
  try{
    await navigator.clipboard.writeText(block.textContent);
    button.textContent='Copied';
  }catch{
    const r=document.createRange(); r.selectNodeContents(block);
    const s=window.getSelection(); s.removeAllRanges(); s.addRange(r);
    button.textContent="Selected";
  }
  timer=setTimeout(()=>button.textContent='Copy',2200);
});
