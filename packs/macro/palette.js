// Persist only stable identities. Resolve them against the current catalog
// every time, so a shortcut never carries an old spec or bypasses a policy.
export function actionKey(spec){
  if(spec.customId)return 'macro:'+spec.customId
  if(spec.plugin)return JSON.stringify([spec.flow?'flow':'tool',spec.plugin,spec.server,spec.rawName])
  return 'builtin:'+(spec.name||spec.kind)
}

export function palettePreferences(storage){
  const key='sidebar.macroActions'
  let data
  try{data=JSON.parse(storage().getItem(key))}catch{}
  const read=field=>new Set(Array.isArray(data?.[field])?data[field].filter(s=>typeof s==='string'):[])
  const favorites=read('favorites'),folded=read('folded')
  let recent=[...read('recent')].slice(0,20)
  function save(){
    try{storage().setItem(key,JSON.stringify({favorites:[...favorites],folded:[...folded],recent}))}catch{}
  }
  return {
    favorites,folded,
    get recent(){return recent},
    toggleFavorite(id){
      if(!favorites.delete(id))favorites.add(id)
      save()
    },
    remember(id){
      recent=[id,...recent.filter(key=>key!==id)].slice(0,20)
      save()
    },
    fold(id,closed){
      if(folded.has(id)===closed)return
      if(closed)folded.add(id)
      else folded.delete(id)
      save()
    }
  }
}

// Keep the library's sibling order and folder IDs, including when siblings
// have identical display names or a folder name contains a slash.
export function customActions(items,definitions,active){
  const children=new Map()
  for(const item of items){
    const parent=item.parent??null
    if(!children.has(parent))children.set(parent,[])
    children.get(parent).push(item)
  }
  function list(id,path){
    const rows=[]
    for(const item of children.get(id)??[]){
      if(item.kind==='folder'){
        const nested=list(item.id,[...path,item.name])
        if(nested.length)rows.push({folderId:item.id,label:item.name,items:nested})
      }else if(item!==active&&definitions.has(item.id)&&item.action.enabled){
        const location=path.join(' / ')
        const description=[[...path,item.name].join(' / '),item.action.description].filter(Boolean).join('\n')
        rows.push({kind:'call',name:'custom-'+item.id,customId:item.id,title:item.name,location,description})
      }
    }
    return rows
  }
  return list(null,[])
}

export function paletteRows(categories,custom,prefs,mode,query){
  const lookup=new Map(),groups=[]
  const flat=mode!=='all'
  function group(label,items,key,folderId){
    const children=[]
    let count=0
    for(const spec of items){
      if(spec.folderId){
        const nested=group(spec.label,spec.items,'folder:'+spec.folderId,spec.folderId)
        if(nested.count)children.push(nested)
        count+=nested.count
        continue
      }
      const title=spec.title||spec.rawName
      const category=spec.customId?'自定义动作':label
      if(query&&![title,spec.description,spec.rawName,category,spec.plugin].some(s=>s?.toLowerCase().includes(query)))continue
      const id=actionKey(spec)
      const row={spec,id,title,location:spec.location||category}
      // Use the original spec object: built-in actions are recognized by identity.
      if(flat)lookup.set(id,row)
      else children.push(row)
      count++
    }
    return {key,label,folderId,items:children,count}
  }
  if(custom.length)groups.push(group('自定义动作',custom,'custom'))
  for(const [label,specs] of categories)groups.push(group(label,specs,'category:'+label))
  if(!flat)return groups.filter(g=>g.count)
  const order=mode==='favorites'?[...prefs.favorites].reverse():prefs.recent
  return order.map(id=>lookup.get(id)).filter(Boolean)
}
