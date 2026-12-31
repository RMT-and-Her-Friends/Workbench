import test from 'node:test'
import assert from 'node:assert/strict'
import {actionKey,customActions,palettePreferences,paletteRows} from '../../packs/macro/palette.js'

function memory(){
  const store=new Map()
  return ()=>({getItem:k=>store.get(k),setItem:(k,v)=>store.set(k,v)})
}

test('favorites resolve the current tool, service and policy rather than an old display name',()=>{
  const prefs=palettePreferences(memory())
  const tool={plugin:'p',server:'s',rawName:'run',title:'原名',name:'run'}
  const key=actionKey(tool)
  prefs.toggleFavorite(key)
  prefs.remember(key)
  const others=[{...tool,plugin:'other'},{...tool,server:'other'},{...tool,flow:{}},
    {kind:'run'},{customId:'run'}]
  const rows=(mode,items)=>paletteRows(new Map([['分类',items]]),[],prefs,mode,'')
  const updated={...tool,blocked:true,title:'新名',name:'run_2'}
  for(const mode of ['favorites','recent']){
    assert.deepEqual(rows(mode,others),[])
    const result=rows(mode,[...others,updated])
    assert.equal(result.length,1)
    assert.equal(result[0].spec,updated)
    assert.equal(result[0].spec.blocked,true)
    assert.equal(result[0].title,'新名')
  }
})

test('folders use IDs, retain library order and disappear when empty, hidden or editing self',()=>{
  const folder=(id,parent,name)=>({kind:'folder',id,parent,name})
  const macro=(id,parent,enabled=true)=>({kind:'macro',id,name:'同名',parent,action:{enabled}})
  const self=macro('self','b'),leaf=macro('c','deep')
  const items=[self,folder('b',null,'同名'),folder('a',null,'同名'),folder('deep','a','分类 / 工作'),
    leaf,macro('d','a',false),macro('e','b'),macro('f',null)]
  const index=new Map(items.map(i=>[i.id,i]))
  const custom=()=>customActions(items,index,self)
  const prefs=palettePreferences(memory())
  const groups=paletteRows([],custom(),prefs,'all','')
  assert.equal(groups[0].count,3)
  assert.deepEqual(groups[0].items.map(r=>r.folderId||r.spec.customId),['b','a','f'])
  const matched=paletteRows([],custom(),prefs,'all','工作')
  assert.equal(matched[0].count,1)
  assert.equal(matched[0].items[0].items[0].items[0].location,'同名 / 分类 / 工作')
  prefs.toggleFavorite(actionKey({customId:'c'}))
  leaf.action.enabled=false
  assert.deepEqual(paletteRows([],custom(),prefs,'favorites',''),[])
  assert.deepEqual(custom().map(i=>i.folderId||i.customId),['b','f'])
  leaf.action.enabled=true
  assert.equal(paletteRows([],custom(),prefs,'favorites','工作')[0].spec.customId,'c')
})

test('recent list keeps the last 20 distinct insertions, independently of favorites and folders',()=>{
  const store=memory(),prefs=palettePreferences(store)
  prefs.fold('folder:1',true)
  prefs.toggleFavorite('1')
  for(let i=0;i<25;i++)prefs.remember(String(i))
  prefs.remember('6')
  const saved=palettePreferences(store)
  assert.equal(saved.recent.length,20)
  assert.deepEqual(saved.recent.slice(0,3),['6','24','23'])
  assert.equal(new Set(saved.recent).size,20)
  assert.equal(saved.recent.includes('1'),false)
  assert.equal(saved.favorites.has('1'),true)
  assert.equal(saved.folded.has('folder:1'),true)
})

test('a damaged or unavailable preference store leaves the picker usable',()=>{
  for(const store of [()=>({getItem:()=>'{'}),()=>{throw new Error('unavailable')}]){
    const prefs=palettePreferences(store)
    prefs.toggleFavorite('builtin:if')
    prefs.remember('builtin:if')
    const spec={kind:'if',title:'条件判断'}
    assert.equal(paletteRows([['流程控制',[spec]]],[],prefs,'favorites','条件')[0].spec,spec)
    assert.deepEqual(prefs.recent,['builtin:if'])
  }
})
