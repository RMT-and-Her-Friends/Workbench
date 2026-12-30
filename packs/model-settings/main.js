import {openConnections,affected,validateDraft} from './connections.js'

export function activate(ctx){
  const {h}=ctx.views
  let opened
  ctx.commands.register('model.settings',()=>{
    if(opened?.open)return
    const dialog=h('dialog','model-settings')
    opened=dialog
    dialog.dataset.role='model-settings'
    const heading=h('h2','','模型连接'),source=h('small','source'),body=h('div','connections')
    const status=h('p','notice'),footer=h('footer','actions')
    status.setAttribute('role','status')
    const close=button('完成',()=>dialog.close(),'close')
    dialog.append(h('header','line',h('div','grow',heading,source),close),status,body,footer)
    const off=ctx.views.mount('dialog',dialog)
    let book,busy=false,current=0,clearSecret=()=>{}
    dialog.onclose=()=>{current++;clearSecret();off();if(opened===dialog)opened=null}
    dialog.showModal()
    reload()
    function button(text,action,role,cls=''){
      const b=h('button',cls,text)
      b.dataset.role=role
      b.onclick=async()=>{
        if(busy&&role!=='close')return
        try{await action()}catch{if(dialog.open)status.textContent='操作未完成，请重新打开设置核对连接。'}
      }
      return b
    }
    function page(title,content,actions=[],note=''){
      heading.textContent=title
      body.replaceChildren(...content)
      footer.replaceChildren(...actions)
      status.textContent=note
    }
    async function reload(message=''){
      const id=++current
      clearSecret()
      busy=true
      page('模型连接',[h('p','muted','正在读取所选提供方…')])
      try{
        const service=await ctx.services.discover('model',1)
        if(current!==id)return
        const selected=await openConnections(service,ctx.storage)
        if(current!==id)return
        book=selected
        source.textContent='提供方  '+book.provider
        const pending=book.pending()
        if(pending){
          const outcome=await book.check()
          if(id!==current)return
          if(outcome?.state==='unknown')return list('上次保存尚未核实。请核对下列连接后决定是否结束核对。',pending)
          if(outcome?.state==='committed')return reload('已核实上次提交，现显示最新连接。')
          message='上次修改未提交。'
        }
        list(message)
      }catch{
        if(current===id)page('模型连接',[h('p','muted','请在插件管理中启用并选择支持管理连接的模型服务。')],
          [button('重新读取',()=>reload(),'retry')])
      }finally{if(current===id)busy=false}
    }
    function list(message='',pending=null){
      clearSecret()
      const content=book.connections.map(entry=>{
        const {profile:p,hasKey,available}=entry
        const state=[!p.enabled?'停用':book.primary===p.id?'默认':'启用',!available?'需重设凭据':hasKey?'已设密钥':'无密钥'].join(' · ')
        const card=h('section','connection',
          h('div','line',h('strong','grow',p.label),h('small','state',state)),
          h('p','muted',p.base),
          h('div','line',h('span','grow',p.defaultModel+'  ·  '+p.models.length+' 个模型'),
            pending?null:button('编辑',()=>edit(entry),'edit-connection')))
        card.dataset.connectionId=p.id
        return card
      })
      if(!content.length)content.push(h('p','muted','暂无连接。添加后，各插件可分别选择连接和模型。'))
      if(pending)content.push(h('p','muted','待核对操作 '+pending.operationId+'。结束核对不会重新提交。'))
      const actions=pending?[button('重新核对',()=>reload(),'recheck'),
        button('已核对当前连接',async()=>{await book.acknowledge(pending);await reload()},'acknowledge')]:
        [button('添加连接',()=>edit(),'add-connection','primary')]
      page('模型连接',content,actions,message)
    }
    function edit(entry){
      const previous=entry?.profile
      const p=previous??{id:crypto.randomUUID(),enabled:true,models:[{name:'',images:false,tools:false}]}
      function input(field,value='',placeholder='',type='text'){
        const el=h('input')
        el.type=type
        el.dataset.field=field
        el.value=value
        el.placeholder=placeholder
        return el
      }
      const field=(label,el)=>h('label','field',label,el)
      function toggle(label,key,initial){
        const node=input(key,'','','checkbox')
        node.checked=initial
        return {node,label:h('label','toggle',node,label)}
      }
      const label=input('label',p.label,'如 公司账户'),base=input('base',p.base,'https://…/v1')
      const enabled=toggle('启用','enabled',p.enabled)
      const primary=toggle('默认连接','primary',book.primary===p.id)
      enabled.node.onchange=()=>{if(!enabled.node.checked)primary.node.checked=false}
      primary.node.onchange=()=>{if(primary.node.checked)enabled.node.checked=true}
      const mode=h('select')
      mode.dataset.field='credential'
      if(previous&&entry.available)mode.add(new Option(entry.hasKey?'保留现有密钥':'保留无密钥设置','keep'))
      mode.add(new Option('输入新密钥','replace'))
      mode.add(new Option('无密钥','none'))
      const key=input('key','','只交给上方所示的模型服务','password')
      clearSecret=()=>{key.value=''}
      mode.onchange=()=>{clearSecret();key.hidden=mode.value!=='replace'}
      mode.onchange()
      const models=h('div','models'),rows=[]
      function append(item){
        const name=input('model',item.name,'模型 ID')
        const image=toggle('图片','images',item.images),tools=toggle('工具','tools',item.tools)
        const main=toggle('默认','default',p.defaultModel?item.name===p.defaultModel:!rows.length)
        const row={name,image,tools,main}
        main.node.onchange=()=>{for(const r of rows)r.main.node.checked=r===row}
        const remove=button('移除',()=>{
          if(rows.length<=1){status.textContent='每个连接至少需要一个模型。';return}
          rows.splice(rows.indexOf(row),1)
          line.remove()
          if(main.node.checked)rows[0].main.node.checked=true
        },'remove-model')
        name.setAttribute('aria-label','模型名称')
        const line=h('div','line model',name,image.label,tools.label,main.label,remove)
        rows.push(row)
        models.append(line)
      }
      p.models.forEach(append)
      const add=button('添加模型',()=>{if(rows.length<64)append({})},'add-model')
      const panel=h('div','editor',field('连接名称',label),field('服务地址',base),
        h('div','line',enabled.label,primary.label),
        field('凭据',mode),key,h('div','line',h('strong','grow','可用模型'),add),models,
        h('p','muted','能力按服务实际支持的项目勾选。工具选项只允许提出调用建议。'))
      function draw(note=''){
        const actions=[]
        if(previous)actions.push(button('删除连接',()=>review(null),'remove-connection','danger'))
        actions.push(button('取消',()=>list(),'back'),
          button('下一步',prepare,'review-connection','primary'))
        page(previous?'编辑连接':'添加连接',[panel],actions,note)
      }
      function prepare(){
        const draft={profile:{id:p.id,label:label.value.trim(),base:base.value.trim(),
          enabled:enabled.node.checked,models:rows.map(r=>({name:r.name.value.trim(),images:r.image.node.checked,tools:r.tools.node.checked})),
          defaultModel:rows.find(r=>r.main.node.checked)?.name.value.trim()},primary:primary.node.checked,
          credential:mode.value==='replace'?{mode:'replace',value:key.value}:{mode:mode.value}}
        try{validateDraft(draft,previous)}catch(e){status.textContent=e.message;return}
        return review(draft)
      }
      async function review(draft){
        busy=true
        try{
          const active=previous?await book.activity(p.id):[]
          if(!dialog.open)return
          const stopped=affected(active,previous,draft,entry?.hasKey)
          const next=draft?.profile??p
          const summary=[h('h3','',next.label),h('p','muted',next.base),
            h('p','',next.models.map(m=>m.name+(m.name===next.defaultModel?'（默认）':'')).join('、'))]
          if(draft)summary.push(h('p','',[
            !next.enabled?'停用连接':draft.primary?'设为默认连接':'启用连接',
            {keep:'保留现有凭据设置',none:'不使用密钥',replace:'将新密钥交给 '+book.provider}[draft.credential.mode]
          ].join(' · ')))
          else summary.push(h('p','danger','删除此连接及已保存的凭据。'))
          if(stopped.length){
            summary.push(h('p','danger','以下 '+stopped.length+' 个请求将停止。已经发送的内容无法撤回。'))
            for(const job of stopped)summary.push(h('p','muted',job.model+' · '+job.token.slice(0,12)))
          }
          const actions=[button('返回编辑',()=>draw(),'back')]
          if(stopped.length)actions.push(button('等待后重新核对',()=>review(draft),'refresh-activity'))
          const verb=draft?'保存':'删除'
          actions.push(button(stopped.length?'停止并'+verb:'确认'+verb,()=>save(draft,stopped),'commit-connection','primary'))
          page('核对连接',summary,actions)
        }catch{status.textContent='无法核对受影响的请求，请重新读取连接。'}
        finally{busy=false}
      }
      async function save(draft,stopped){
        busy=true
        clearSecret()
        page('模型连接',[h('p','muted','正在核对并提交…')])
        try{
          const result=await book.write(draft??{id:p.id},stopped)
          if(!dialog.open)return
          if(result.state==='failed'&&result.code==='activityChanged'){
            draw('受影响的请求已变化。请重新核对，若更换密钥须再次输入。')
          }else if(result.state==='failed'){
            await reload('修改未提交。请检查连接设置与当前版本。')
          }else await reload(result.state==='committed'?(draft?'连接已保存。':'连接已删除。'):'')
        }catch{if(dialog.open)await reload('提交回执待核对。')}
        finally{busy=false}
      }
      draw()
    }
  })
}
