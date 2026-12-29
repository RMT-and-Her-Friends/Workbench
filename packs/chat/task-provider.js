export function chatExecutor(service,{open}){
  const view=service.present('chat',{
    label:'AI 对话',
    attributes:record=>({chatId:record.owner}),
    actions:record=>[{role:'task-chat',reveal:true,label:record.state==='approval'?'前往确认':'查看对话',
      run:()=>open(record.owner)}],
  })
  return {rename:chat=>view.rename(chat.id,chat.title),remove:view.remove}
}
