// Join only against this immutable host definition. The service describes
// saved bindings and editor affordances. It cannot supply grants or targets.
export function actionCatalog(tools,bindings){
  const byDefinition=new Map()
  for(const binding of bindings){
    const key=binding?.definition
    if(typeof key==='string'&&key)byDefinition.set(key,byDefinition.has(key)?null:binding)
  }
  const actions=[],flows=[]
  for(const tool of tools){
    const info=byDefinition.get(tool.definition)
    if(!info||!info.macroDefinition)continue
    const item={...tool}
    for(const key of ['macro','flow','macroDefinition','legacyDefinition','previousDefinition',
      'additionalPrevious','previousFields','equivalentMacroDefinition','compatibleMacroDefinitions']){
      if(Object.hasOwn(info,key))item[key]=info[key]
    }
    if(!item.flow){
      actions.push(item)
      continue
    }
    // Protocol state belongs to the interpreter, never the parameter form.
    const schema=structuredClone(tool.parameters)
    if(schema?.properties)delete schema.properties._flow
    if(Array.isArray(schema?.required))schema.required=schema.required.filter(key=>key!=='_flow')
    flows.push({...item,parameters:schema})
  }
  return {tools:actions,flows}
}
