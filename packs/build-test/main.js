export function activate(ctx){
  const {h,mount}=ctx.views
  const open=h('button','','构建与测试')
  open.dataset.role='build-test'
  open.onclick=async()=>{
    try{
      const projects=await ctx.process.projects()
      const dialog=h('dialog','',h('h2','','已授权项目'))
      const close=h('button','','关闭')
      close.onclick=()=>dialog.close()
      for(const name of projects){
        const start=h('button','',name)
        start.onclick=async()=>{
          start.disabled=true
          try{await ctx.process.run(name);dialog.close()}
          catch(e){ctx.notify(e.detail||e.message);start.disabled=false}
        }
        dialog.append(start)
      }
      dialog.append(close)
      dialog.onclose=mount('dialog',dialog)
      dialog.showModal()
    }catch(e){ctx.notify(e.detail||e.message)}
  }
  mount('titlebar',open)
}
