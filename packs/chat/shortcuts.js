const navigation=new Map([['n','chat.new'],['k','chat.search'],[',','settings.open']])
export function resolve(e,{area,role}){
  const key=e.key.toLowerCase(),mod=e.ctrlKey||e.metaKey
  if(mod&&!e.shiftKey&&navigation.has(key))return navigation.get(key)
  if(role==='search'){
    if(key==='escape')return 'chat.leaveSearch'
    if(key==='enter'&&!mod)return 'chat.searchAgain'
    return
  }
  if(role==='composer'&&key==='enter'&&!e.shiftKey)return 'chat.send'
  if(area==='side'&&key==='escape'&&role==='chat-tool-search')return 'tools.leave'
  if(area==='content'&&key==='escape')return 'chat.stop'
}
