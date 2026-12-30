import test from 'node:test'
import assert from 'node:assert/strict'
import {catalogSkills,selectForTurn,checkSelection,autoOption} from '../packs/chat/skill-selection.js'

const guide=(id,extra={})=>({id,command:'/demo:'+id,description:'read only',source:{plugin:'demo'},
  revision:'r1',context:'v1-'+id,manual:true,automatic:true,modes:['manual','automatic'],missing:[],limited:[],...extra})
const a=guide('a'),b=guide('b'),c=guide('c')
const reference=({id,context,revision},mode)=>({id,context,revision,mode,resources:[]})

test('manual choices dominate in user order, and selections never become MCP tools',()=>{
  const entries=catalogSkills([a,b,c],[a,b,c])
  const names=[autoOption(c),autoOption(b),'files__read']
  const plan=selectForTurn('ask',names,[b,a],entries)
  assert.deepEqual(plan,{tools:['files__read'],skills:[reference(b,'manual'),reference(a,'manual'),reference(c,'automatic')]})
  assert.deepEqual(selectForTurn('retry',names,[a],entries),{tools:['files__read']})
  assert.deepEqual(selectForTurn('summary',names,[b],entries),{tools:[]})
  assert.deepEqual(selectForTurn('ask',[],[],entries),{tools:[]})
  assert.throws(()=>selectForTurn('ask',[autoOption(c)],[a],catalogSkills([a,b],[])),/重新/)
})

test('source, version, policy and dependency changes pause affected preferences without name fallback',()=>{
  const picked=guide('a',{version:'1.0.0'})
  for(const [update,reason] of [
    [{id:'other'},/来源/],[{revision:'next',version:'2.0.0'},/内容/],
    [{context:'other'},/范围/],[{modes:[],missing:['服务 math']},/服务 math/],
  ]){
    const replacement=guide('a',update)
    const index=catalogSkills([replacement],[replacement])
    assert.match(checkSelection(picked,index,'manual'),reason)
    assert.throws(()=>selectForTurn('ask',[],[picked],index),reason)
  }
  const noAuto=catalogSkills([a],[])
  assert.match(checkSelection(a,noAuto,'automatic'),/自动/)
  assert.equal(checkSelection(a,noAuto,'manual'),'')
  assert.throws(()=>selectForTurn('ask',[],Array.from({length:9},(_,i)=>guide(''+i)),
    catalogSkills(Array.from({length:9},(_,i)=>guide(''+i)),[])),/8/)
})
