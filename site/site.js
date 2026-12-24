const metrics = {
  repairs:{
    title:'Coding issues solved · SWE-bench Pro',max:60,
    bars:[['GPT-6 Luna',45,'45 / 60 · 75.0%'],['GPT-6 Luna + Memento',47,'47 / 60 · 78.3%',true]],
    finding:'47 solved with Memento, 45 without',
    method:'We gave the same AI model 60 real issues from two open-source projects, with and without Memento. Memento helped solve five more and missed three that the model solved alone. A gap this small could be chance. The likely range runs from −5.0 to +13.3 percentage points.',
    page:'repairs.html',link:'See all 60 issues'
  },
  tokens:{
    title:'Tokens read in the first search step',max:300000,
    bars:[['Codex alone · 120 lookups',294711,'294,711'],['Memento · 120 lookups',72934,'72,934',true],['Memento · 30 questions',31036,'31,036',true]],
    finding:'89.5% fewer tokens to find code',
    method:'Before an agent can fix something, it has to find the right code. Across 30 tasks, asking Memento one question each time returned far less text than Codex read in its recorded searches. With the same number of lookups, the saving was 75.3%. This covers the first search step only. We haven’t measured the saving on a whole session.',
    page:'exploration.html#holdout',link:'Token results'
  },
  paths:{
    title:'Files that needed changing, found by each search',max:108,
    bars:[['Codex alone · 120 lookups',97,'97 / 108'],['Memento · 120 lookups',102,'102 / 108',true],['Memento · 30 questions',99,'99 / 108',true]],
    finding:'The right files, with fewer searches',
    method:'We looked at 30 past coding tasks and the 108 existing files their fixes changed. One question to Memento per task turned up 99 of them. Codex’s recorded searches turned up 97 using four times as many lookups. A file counts as found if its name appears in the results.',
    page:'exploration.html#holdout',link:'File results'
  },
  calls:{
    title:'Links between functions found · TypeScript',max:100,
    bars:[['SpannerCG',89.07,'89.07%'],['Memento',85.41,'85.41%',true],['SpannerCG + compiler data',89.94,'89.94%'],['Memento + compiler data',93.79,'93.79%',true]],
    finding:'Ahead when compiler data is available',
    method:'To follow how code works, a tool needs to know which function calls which. SpannerCG, another code search tool, found more of these links on its own. Memento found more when both tools could use data from the code’s compiler. We checked 4,511 calls in one project.',
    page:'methods.html#call-target-accuracy',link:'Code link results'
  },
  speed:{
    title:'Time to update after one code change',max:850,
    bars:[['SpannerCG 0.1.19',811.45,'811.45 ms'],['Memento 0.3.0',88.60,'88.60 ms',true]],
    finding:'9.2× faster after a code change',
    method:'Memento has to notice when your code changes. We added one function to a project and timed how long each tool took to pick it up on the same computer. These are the middle times from five runs each. Sharing the update online isn’t included.',
    page:'methods.html#native-indexing',link:'Speed results'
  },
  search:{
    title:'Code questions with a match in the top 10 · CoSQA',max:100,
    bars:[['Matching words only',64,'64.0%'],['Matching words and meaning',75.2,'75.2%',true]],
    finding:'Better matches when search understands meaning',
    method:'Memento can use a small AI model on your computer to match by meaning as well as exact words. That raised the number of questions with a match from 320 to 376 out of 500. The model, Potion Code v2, is optional.',
    page:'methods.html#code-search',link:'Code search results'
  },
  scale:{
    title:'Search time · 95% finish within',max:32,
    bars:[['Looking up a named note',.231,'0.231 ms',true],['Searching for a rare term',.297,'0.297 ms',true],['Searching for a common term',31.478,'31.478 ms',true]],
    finding:'Quick searches across 100,000 notes',
    method:'We filled Memento with made-up notes from 2,000 projects and 100 teams. Loading them all took 5.95 seconds, and searches took a fraction of a second. This ran on one computer. We haven’t tested it with thousands of people at once or measured the speed of shared cloud storage.',
    page:'methods.html#scale-and-correctness',link:'Large team results'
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
