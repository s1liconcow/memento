const metrics = {
  repairs:{
    title:'SWE-bench Pro · 60 paired issues',max:60,
    bars:[['GPT-6 Luna',45,'45 / 60 · 75.0%'],['GPT-6 Luna + Memento',47,'47 / 60 · 78.3%',true]],
    finding:'Five fixes gained, three lost',
    method:'We ran 120 Luna sessions on 30 Ansible and 30 qutebrowser issues. The net change was +3.3 percentage points. The 95% interval spans −5.0 to +13.3 points, so a drop remains possible.',
    page:'repairs.html',link:'All 60 pairs'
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
    bars:[['SpannerCG',89.07,'89.07%'],['Memento',85.41,'85.41%',true],['SpannerCG + SCIP',89.94,'89.94%'],['Memento + SCIP',93.79,'93.79%',true]],
    finding:'The compiler index changes the result',
    method:'SpannerCG found 165 more targets without compiler data. With the same SCIP input, Memento found 174 more. We checked 4,511 call sites in the SpannerCG repository against TypeScript 5.9.3.',
    page:'methods.html#call-target-accuracy',link:'Target accuracy'
  },
  speed:{
    title:'Local refresh after one edit',max:850,
    bars:[['SpannerCG 0.1.19',811.45,'811.45 ms'],['Memento 0.3.0',88.60,'88.60 ms',true]],
    finding:'9.2× faster on one TypeScript edit',
    method:'We added one function to the same file in the SpannerCG repository. Both tools found it. Times are medians of five runs per local indexer, including process startup. Cloud publishing and compiler passes are excluded.',
    page:'methods.html#native-indexing',link:'Index timings'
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
  document.getElementById('baseline').hidden = name !== 'calls' && name !== 'speed';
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
