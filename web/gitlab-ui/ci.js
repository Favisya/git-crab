import{n as c,_ as I,s as l,a as r,V as L}from"./_plugin-vue2_normalizer-C19ar6oa.js";import{G as f,s as m,m as D}from"./mount-DfcbPv9b.js";import{r as j,c as A,a as O,f as R,F as C}from"./constants-BjgBYXWe.js";import{c as U,f as P}from"./commit-datetime-CLAb0JBk.js";import{g as d}from"./index-CQmbxg85.js";import{_ as z}from"./modal-CQvAIvZK.js";import{_ as M,a as k}from"./close_button-DXYzeg5r.js";import{_ as H,a as V,b as E,m as W}from"./disclosure_dropdown-CTY0O-QM.js";import{_ as Y}from"./base_dropdown-cucw9BCW.js";import{c as K}from"./csrf-Bh7WY0j5.js";import"./button-Bu5eAUGG.js";import"./_baseFor-BVlNy9nG.js";import"./isPlainObject-CTkffxIC.js";const Q={name:"CiIcon",components:{GlIcon:I},directives:{GlTooltip:f},props:{status:{type:Object,required:!0,validator(t){const{icon:e}=t;return typeof e=="string"&&e.startsWith("status")}},showStatusText:{type:Boolean,required:!1,default:!1},showTooltip:{type:Boolean,required:!1,default:!0},useLink:{type:Boolean,default:!0,required:!1}},emits:["ci-status-badge-click"],computed:{href(){return this.useLink?this.status.detailsPath||this.status.details_path:null},fullText(){return m(l("CICD|Status: %{status}"),{status:this.status?.text})},attributes(){const t={text:this.showStatusText?this.status.text:null,tooltip:!this.showStatusText&&this.showTooltip?this.fullText:null},e=this.showStatusText?null:this.fullText;return this.href?{is:"a",href:this.href,ariaLabel:e,...t}:{is:"span",srOnlyText:e,...t}},icon(){return this.status.icon?`${this.status.icon}_borderless`:null},variant(){switch(this.status.icon){case"status_success":return"success";case"status_warning":case"status_pending":return"warning";case"status_failed":return"danger";case"status_running":return"info";default:return"neutral"}}}};var X=function(){var e=this,n=e._self._c;return n(e.attributes.is,{directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.viewport.left",modifiers:{viewport:!0,left:!0}}],tag:"component",staticClass:"ci-icon gl-inline-flex gl-items-center gl-text-sm",class:`ci-icon-variant-${e.variant}`,attrs:{variant:e.variant,title:e.attributes.tooltip,"aria-label":e.attributes.ariaLabel,href:e.attributes.href,"data-testid":"ci-icon"},on:{click:function(i){return e.$emit("ci-status-badge-click")}}},[n("span",{staticClass:"ci-icon-gl-icon-wrapper"},[n("gl-icon",{attrs:{name:e.icon}})],1),e.attributes.text?n("span",{staticClass:"gl-ml-2 gl-mr-3 gl-self-center gl-whitespace-nowrap gl-leading-1",attrs:{"data-testid":"ci-icon-text"}},[e._v(e._s(e.attributes.text))]):e._e(),e.attributes.srOnlyText?n("span",{staticClass:"gl-sr-only",attrs:{"data-testid":"ci-icon-sr-text"}},[e._v(e._s(e.attributes.srOnlyText))]):e._e()])},Z=[],ee=c(Q,X,Z);const S=ee.exports,te={data(){return{remainingTime:P(0),remainingTimeIntervalId:null}},mounted(){this.startRemainingTimeInterval()},beforeDestroy(){this.remainingTimeIntervalId&&clearInterval(this.remainingTimeIntervalId)},computed:{isDelayedJob(){return this.job?.scheduled||this.job?.scheduledAt},scheduledTime(){return this.job.scheduled_at||this.job.scheduledAt}},watch:{isDelayedJob(){this.startRemainingTimeInterval()}},methods:{startRemainingTimeInterval(){this.remainingTimeIntervalId&&clearInterval(this.remainingTimeIntervalId),this.isDelayedJob&&(this.updateRemainingTime(),this.remainingTimeIntervalId=setInterval(()=>this.updateRemainingTime(),1e3))},updateRemainingTime(){const t=U(this.scheduledTime);this.remainingTime=P(t)}}},g=d(`fragment Job on CiJob {
  id
  detailedStatus {
    id
    action {
      id
      confirmationMessage
      icon
      path
      title
    }
  }
}
`);g.definitions=[...new Set([...g.definitions])];const v=d(`#import "../fragments/job.fragment.graphql"

mutation cancelPipelineMiniGraphJob($id: CiBuildID!) {
  jobCancel(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);v.definitions=[...new Set([...v.definitions,...g.definitions])];const b=d(`#import "../fragments/job.fragment.graphql"

mutation playPipelineMiniGraphJob($id: CiProcessableID!) {
  jobPlay(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);b.definitions=[...new Set([...b.definitions,...g.definitions])];const y=d(`#import "../fragments/job.fragment.graphql"

mutation retryPipelineMiniGraphJob($id: CiProcessableID!) {
  jobRetry(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);y.definitions=[...new Set([...y.definitions,...g.definitions])];const x=d(`#import "../fragments/job.fragment.graphql"

mutation unschedulePipelineMiniGraphJob($id: CiBuildID!) {
  jobUnschedule(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);x.definitions=[...new Set([...x.definitions,...g.definitions])];const ne={name:"JobActionModal",i18n:{title:l("PipelineGraph|Are you sure you want to run %{jobName}?"),confirmationText:l("PipelineGraph|Do you want to continue?"),actionCancel:{text:r("Cancel")}},components:{GlModal:z},model:{prop:"visible",event:"change"},props:{customMessage:{type:String,required:!0},visible:{type:Boolean,required:!1,default:!1},jobName:{type:String,required:!0}},emits:["change","confirm"],computed:{modalText(){return{confirmButton:{text:m(r("Yes, run %{jobName}"),{jobName:this.jobName})},title:m(this.$options.i18n.title,{jobName:this.jobName})}}}};var ie=function(){var e=this,n=e._self._c;return n("gl-modal",{attrs:{"modal-id":"job-action-modal","action-cancel":e.$options.i18n.actionCancel,"action-primary":e.modalText.confirmButton,title:e.modalText.title,visible:e.visible},on:{primary:function(i){return e.$emit("confirm")},change:function(i){return e.$emit("change",i)}}},[n("div",[n("p",[e._v(e._s(e.customMessage))]),n("span",[e._v(e._s(e.$options.i18n.confirmationText))])])])},se=[],oe=c(ne,ie,se);const ae=oe.exports,p={errors:{cancelJob:l("Pipeline|There was a problem canceling the job."),playJob:l("Pipeline|There was a problem running the job."),retryJob:l("Pipeline|There was a problem running the job again."),unscheduleJob:l("Pipeline|There was a problem unscheduling the job.")}},re={name:"JobActionButton",JOB_ACTIONS:{cancel:{dataName:"jobCancel",error:p.errors.cancelJob,mutation:v},play:{dataName:"jobPlay",error:p.errors.playJob,mutation:b},stop:{dataName:"jobPlay",error:p.errors.playJob,mutation:b},retry:{dataName:"jobRetry",error:p.errors.retryJob,mutation:y},"time-out":{dataName:"jobUnschedule",error:p.errors.unscheduleJob,mutation:x}},i18n:p,components:{GlButton:k,GlIcon:I,GlLoadingIcon:M,JobActionModal:ae},directives:{GlTooltip:f},props:{jobId:{type:String,required:!0},jobAction:{type:Object,required:!0},jobName:{type:String,required:!0},disabled:{type:Boolean,required:!1,default:!1}},emits:["job-action-executed"],data(){return{isLoading:!1,showConfirmationModal:!1}},computed:{actionType(){return this.jobAction.icon},hasConfirmationModal(){return this.jobAction?.confirmationMessage!==null}},methods:{onActionButtonClick(){this.hasConfirmationModal?this.showConfirmationModal=!0:this.executeJobAction()},async executeJobAction(){const t=this.$options.JOB_ACTIONS[this.actionType];try{this.isLoading=!0;const{data:{[t.dataName]:{errors:e}}}=await this.$apollo.mutate({mutation:t.mutation,variables:{id:this.jobId},context:{featureCategory:"continuous_integration"}});e.length&&j(this.$options.name,new Error(e.join(", ")))}catch(e){A({message:t.error}),j(this.$options.name,e)}finally{this.isLoading=!1,this.$emit("job-action-executed")}}}};var le=function(){var e=this,n=e._self._c;return n("div",[n("gl-button",{directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.viewport.left",modifiers:{viewport:!0,left:!0}}],staticClass:"gl-h-6 gl-w-6 !gl-rounded-full !gl-p-0",attrs:{title:e.jobAction.title,"aria-label":e.jobAction.title,disabled:e.isLoading||e.disabled,size:"small","data-testid":"ci-action-button"},on:{click:function(i){return i.preventDefault(),e.onActionButtonClick.apply(null,arguments)}}},[e.isLoading?n("gl-loading-icon",{attrs:{size:"sm"}}):n("gl-icon",{attrs:{name:e.jobAction.icon,size:12}})],1),e.hasConfirmationModal?n("job-action-modal",{attrs:{"job-name":e.jobName,"custom-message":e.jobAction.confirmationMessage},on:{confirm:e.executeJobAction},model:{value:e.showConfirmationModal,callback:function(i){e.showConfirmationModal=i},expression:"showConfirmationModal"}}):e._e()],1)},ce=[],de=c(re,le,ce);const q=de.exports,ue={name:"JobNameComponent",components:{CiIcon:S},props:{name:{type:String,required:!0},status:{type:Object,required:!0},iconSize:{type:Number,required:!1,default:16}}};var pe=function(){var e=this,n=e._self._c;return n("span",{staticClass:"gl-flex gl-items-center"},[n("ci-icon",{staticClass:"gl-leading-0",attrs:{size:e.iconSize,status:e.status,"show-tooltip":!1,"use-link":!1}}),n("span",{staticClass:"gl-line-clamp-2 gl-pl-3 gl-text-left gl-wrap-anywhere",attrs:{title:e.name}},[e._v(" "+e._s(e.name)+" ")])],1)},me=[],ge=c(ue,pe,me);const be=ge.exports,he={name:"JobDropdownItem",components:{JobActionButton:q,JobNameComponent:be,GlDisclosureDropdownItem:H},directives:{GlTooltip:f},mixins:[te],props:{job:{type:Object,required:!0}},emits:["job-action-executed"],computed:{hasJobAction(){return!!(this.status?.action?.id&&this.status?.action?.icon)},item(){return{text:this.job.name,href:this.status?.detailsPath||this.status?.deploymentDetailsPath||""}},status(){return this.job.detailedStatus||this.job.status},isFailed(){return this.status?.group==="failed"},tooltipText(){const t=O(this.status?.tooltip);return this.isDelayedJob?m(t,{remainingTime:this.remainingTime}):t},hasUnauthorizedManualAction(){return!this.status?.action&&this.status?.group==="manual"},unauthorizedManualAction(){return{title:r("You are not authorized to run this manual job"),icon:this.status?.label?.split(" ")[1],confirmationMessage:null}}}};var fe=function(){var e=this,n=e._self._c;return n("gl-disclosure-dropdown-item",{staticClass:"ci-job-component",class:{"ci-job-item-failed":e.isFailed},attrs:{item:e.item,"data-testid":"ci-job-item"},scopedSlots:e._u([{key:"list-item",fn:function(){return[n("div",{staticClass:"-gl-my-2 gl-flex gl-items-center gl-justify-between"},[n("job-name-component",{directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.viewport.left",modifiers:{viewport:!0,left:!0}}],attrs:{title:e.tooltipText,name:e.job.name,status:e.status,"data-testid":"job-name"}}),e.hasJobAction?n("job-action-button",{staticClass:"gl-ml-6",attrs:{"job-id":e.job.id,"job-action":e.status.action,"job-name":e.job.name},on:{"job-action-executed":function(i){return e.$emit("job-action-executed")}}}):e._e(),e.hasUnauthorizedManualAction?n("job-action-button",{staticClass:"gl-ml-6",attrs:{disabled:"","job-id":e.job.id,"job-action":e.unauthorizedManualAction,"job-name":e.job.name}}):e._e()],1)]},proxy:!0}])})},_e=[],we=c(he,fe,_e);const B=we.exports,$=d(`# @feature_category: continuous_integration
query getPipelineStageJobs($id: CiStageID!) {
  ciPipelineStage(id: $id) {
    id
    jobs {
      nodes {
        id
        detailedStatus {
          id
          action {
            id
            confirmationMessage
            icon
            path
            title
          }
          detailsPath
          deploymentDetailsPath
          group
          hasDetails
          icon
          tooltip
          label
        }
        name
        scheduled
        scheduledAt
      }
    }
  }
}
`);$.definitions=[...new Set([...$.definitions])];const T=d(`# @feature_category: continuous_integration
subscription stageJobsUpdated($stageId: CiStageID!) {
  ciStageUpdated(stageId: $stageId) {
    id
    detailedStatus {
      id
      action {
        id
        confirmationMessage
        icon
        path
        title
      }
      detailsPath
      deploymentDetailsPath
      group
      hasDetails
      icon
      tooltip
      label
    }
    name
    scheduled
    scheduledAt
  }
}
`);T.definitions=[...new Set([...T.definitions])];const je=12,ve={name:"PipelineStageDropdown",components:{CiIcon:S,GlButton:k,GlDisclosureDropdown:E,GlDisclosureDropdownGroup:V,GlLoadingIcon:M,GlSearchBoxByType:Y,JobDropdownItem:B},directives:{GlTooltip:f},props:{isMergeTrain:{type:Boolean,required:!1,default:!1},stage:{type:Object,required:!0}},emits:["job-action-executed","mini-graph-stage-click"],data(){return{isDropdownOpen:!1,stageJobs:[],search:"",isSubscribed:!1}},apollo:{stageJobs:{fetchPolicy:R.CACHE_AND_NETWORK,query:$,variables(){return{id:this.stage.id}},skip(){return!this.isDropdownOpen},update(t){return t?.ciPipelineStage?.jobs?.nodes||[]},result({data:t}){this.isDropdownOpen&&!this.isSubscribed&&t?.ciPipelineStage&&this.subscribeToJobUpdates()},error(t){A({message:l("Pipelines|There was a problem fetching the pipeline stage jobs.")}),j(this.$options.name,t)}}},computed:{dropdownHeaderText(){return m(r("Stage: %{stageName}"),{stageName:this.stage.name})},dropdownTooltipTitle(){return this.isDropdownOpen?"":`${this.stage.name}: ${this.stage.detailedStatus.tooltip}`},failedJobs(){return this.stageJobs.filter(t=>t.detailedStatus.group===C)},failedJobsGroup(){return{name:l("Pipelines|Failed jobs"),items:this.failedJobs.map(({name:t})=>({text:t}))}},hasFailedJobs(){return!!this.failedJobs.length},hasPassedJobs(){return!!this.passedJobs.length},isLoading(){return this.$apollo.queries.stageJobs.loading},passedJobs(){return this.stageJobs.filter(t=>t.detailedStatus.group!==C)},searchedJobs(){return this.stageJobs.filter(t=>t.name.toLowerCase().includes(this.search.toLowerCase()))},searchVisible(){return!this.isLoading&&this.stageJobs.length>je}},watch:{isDropdownOpen(t){t||this.unsubscribeFromJobUpdates()}},beforeDestroy(){this.unsubscribeFromJobUpdates()},methods:{onShowDropdown(){this.isDropdownOpen=!0,this.$emit("mini-graph-stage-click")},onHideDropdown(){this.isDropdownOpen=!1,this.search=""},subscribeToJobUpdates(){!this.stage.id||this.isSubscribed||(this.isSubscribed=!0,this.jobSubscription=this.$apollo.queries.stageJobs.subscribeToMore({document:T,variables:{stageId:this.stage.id},updateQuery:(t,{subscriptionData:e})=>{const n=e.data.ciStageUpdated;return t?.ciPipelineStage?{...t,ciPipelineStage:{...t.ciPipelineStage,jobs:{...t.ciPipelineStage.jobs,nodes:t.ciPipelineStage.jobs.nodes.map(i=>i.name===n.name?W({},i,n):i)}}}:t}}))},unsubscribeFromJobUpdates(){this.jobSubscription&&(this.jobSubscription?.unsubscribe(),this.isSubscribed=!1,this.jobSubscription=null)},stageAriaLabel(t){return m(r("View Stage: %{title}"),{title:t})}}};var ye=function(){var e=this,n=e._self._c;return n("gl-disclosure-dropdown",{attrs:{"data-testid":"pipeline-mini-graph-dropdown","aria-label":e.stageAriaLabel(e.stage.name),"fluid-width":""},on:{hidden:e.onHideDropdown,shown:e.onShowDropdown},scopedSlots:e._u([{key:"toggle",fn:function({accessibilityAttributes:i}){return[n("gl-button",e._b({directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.hover",value:e.dropdownTooltipTitle,expression:"dropdownTooltipTitle",modifiers:{hover:!0}}],staticClass:"!gl-rounded-full",attrs:{"data-testid":"pipeline-mini-graph-dropdown-toggle",title:e.dropdownTooltipTitle,variant:"link"}},"gl-button",i,!1),[n("ci-icon",{attrs:{status:e.stage.detailedStatus,"show-tooltip":!1,"use-link":!1}})],1)]}},{key:"header",fn:function(){return[n("div",{staticClass:"gl-border-b gl-flex gl-min-h-8 gl-items-center !gl-p-4 gl-text-sm gl-font-bold gl-leading-1 gl-border-b-solid",attrs:{"data-testid":"pipeline-stage-dropdown-menu-title"}},[n("span",[e._v(e._s(e.dropdownHeaderText))])]),e.searchVisible?n("gl-search-box-by-type",{staticClass:"pipeline-mini-graph-search",attrs:{borderless:""},model:{value:e.search,callback:function(i){e.search=i},expression:"search"}}):e._e()]},proxy:!0},{key:"footer",fn:function(){return[!e.isLoading&&e.isMergeTrain?n("div",{staticClass:"gl-border-t gl-px-4 gl-py-3 gl-text-sm gl-text-subtle",attrs:{"data-testid":"merge-train-message"}},[e._v(" "+e._s(e.s__("Pipeline|Merge train pipeline jobs can not be retried"))+" ")]):e._e()]},proxy:!0}])},[e.isLoading?n("div",{staticClass:"gl-flex gl-gap-3 gl-px-4 gl-py-3"},[n("gl-loading-icon",{attrs:{size:"sm"}}),n("span",{staticClass:"gl-leading-normal"},[e._v(e._s(e.__("Loading…")))])],1):n("ul",{staticClass:"gl-m-0 gl-w-34 gl-overflow-y-auto gl-p-0",attrs:{"data-testid":"pipeline-mini-graph-dropdown-menu-list"},on:{click:function(i){i.stopPropagation()}}},[e.search?[e.searchedJobs.length?n("gl-disclosure-dropdown-group",{key:"searched-jobs",attrs:{"data-testid":"searched-jobs"}},e._l(e.searchedJobs,function(i){return n("job-dropdown-item",{key:i.id+"searched",attrs:{job:i},on:{"job-action-executed":function(s){return e.$emit("job-action-executed")}}})}),1):e._e()]:[e.hasFailedJobs?n("gl-disclosure-dropdown-group",{key:"failed-jobs",staticClass:"gl-text-left",attrs:{group:e.failedJobsGroup,"data-testid":"failed-jobs"}},e._l(e.failedJobs,function(i){return n("job-dropdown-item",{key:i.id,attrs:{job:i},on:{"job-action-executed":function(s){return e.$emit("job-action-executed")}}})}),1):e._e(),e.hasPassedJobs?n("gl-disclosure-dropdown-group",{key:"passed-jobs",attrs:{bordered:e.hasFailedJobs,"data-testid":"passed-jobs"}},e._l(e.passedJobs,function(i){return n("job-dropdown-item",{key:i.id,attrs:{job:i},on:{"job-action-executed":function(s){return e.$emit("job-action-executed")}}})}),1):e._e()]],2)])},xe=[],$e=c(ve,ye,xe);const N=$e.exports,Te={name:"PipelineStages",components:{PipelineStageDropdown:N},props:{isMergeTrain:{type:Boolean,required:!1,default:!1},stages:{type:Array,required:!0}},emits:["job-action-executed","mini-graph-stage-click"]};var Se=function(){var e=this,n=e._self._c;return n("div",{staticClass:"gl-contents gl-align-middle"},e._l(e.stages,function(i){return n("div",{key:i.id,staticClass:"pipeline-mini-graph-stage-container dropdown gl-my-1 gl-mr-2 gl-inline-flex gl-align-middle"},[n("pipeline-stage-dropdown",{attrs:{stage:i,"is-merge-train":e.isMergeTrain},on:{"job-action-executed":function(s){return e.$emit("job-action-executed")},"mini-graph-stage-click":function(s){return e.$emit("mini-graph-stage-click")}}})],1)}),0)},Je=[],Ce=c(Te,Se,Je);const Pe=Ce.exports,Ie=["running","pending","canceling","failed","canceled","manual","warning","success","created","scheduled","skipped"];function De({status:t,playable:e},n){return t==="manual"&&e?{id:n,icon:"play",title:r("Run"),confirmationMessage:null}:t==="scheduled"?{id:n,icon:"time-out",title:r("Unschedule"),confirmationMessage:null}:["pending","running"].includes(t)?{id:n,icon:"cancel",title:r("Cancel job"),confirmationMessage:null}:["failed","canceled","success"].includes(t)?{id:n,icon:"retry",title:r("Retry job"),confirmationMessage:null}:null}function Ae(t,e,n){if(t.external){const o=/^https?:\/\//i.test(t.target_url)?t.target_url:null,a=h(t.status,o);return t.description&&(a.label=t.description),a}const i=String(t.id),s=h(t.status,`${e}/-/jobs/${i}`);return n?s.action=De(t,i):t.status==="manual"&&(s.label="manual play action (not allowed)"),s}async function Me(t,e){const n=await fetch("/api/graphql",{method:"POST",signal:e,headers:{"Content-Type":"application/json","X-CSRF-Token":K.token},body:JSON.stringify({query:"mutation($id: CiBuildID!) { jobUnschedule(input: { id: $id }) { job { id } errors } }",variables:{id:t}})});if(!n.ok)throw new Error(`HTTP ${n.status}`);const{data:i,errors:s}=await n.json(),o=i?.jobUnschedule,a=s?.[0]?.message??o?.errors?.[0];if(a||!o?.job)throw new Error(a??r("There was a problem unscheduling the job."));return o.job}function ke({jobs:t,can_manage:e},n){const i=new Map;for(const s of t){i.has(s.stage)||i.set(s.stage,{jobs:[],states:new Set});const o=i.get(s.stage);o.states.add(s.status==="failed"&&s.allow_failure?"warning":s.status);const a=String(s.id),u=Ae(s,n,e);o.jobs.push({id:a,name:s.name,detailedStatus:u,scheduledAt:s.scheduled_at})}return[...i].map(([s,o])=>{const a=Ie.find(u=>o.states.has(u))??"created";return{name:s,id:s,jobs:o.jobs,detailedStatus:h(a)}})}function qe(t,e){return{extends:Pe,components:{PipelineStageDropdown:{extends:N,components:{JobDropdownItem:{extends:B,components:{JobActionButton:{extends:q,methods:{async executeJobAction(){this.isLoading=!0;try{this.actionType==="time-out"?await Me(`gid://gitlab/Ci::Build/${this.jobId}`):await t(this.jobId,this.actionType),this.$emit("job-action-executed")}catch(i){e(i)}finally{this.isLoading=!1}}}}}}},computed:{isLoading(){return!1}},watch:{"stage.jobs":{immediate:!0,handler(i){this.stageJobs=i}}},methods:{__:r,s__:l}}}}}async function Ke(t,{projectPath:e,load:n,runAction:i,onRefresh:s,onError:o}){const a=L.observable({stages:[]});let u=0;const _=async w=>{const F=++u,J=await n();F===u&&(a.stages=ke(J,e),w&&await s(J.status))};await _(!1);const G=qe(i,o);D(t,{render(w){return w(G,{props:{stages:a.stages},on:{"job-action-executed":()=>_(!0).catch(o),"mini-graph-stage-click":()=>_(!1).catch(o)}})}})}const Be={created:["Created","created"],waiting_for_resource:["Waiting for resource","pending"],waiting_for_callback:["Waiting for callback","pending"],preparing:["Preparing","preparing"],pending:["Pending","pending"],running:["Running","running"],success:["Passed","success"],failed:["Failed","failed"],canceling:["Canceling","canceled"],canceled:["Canceled","canceled"],skipped:["Skipped","skipped"],warning:["Passed with warnings","warning"],manual:["Manual","manual"],scheduled:["Scheduled","scheduled"]};function h(t,e){const[n,i]=Be[t]??[t,"notfound"],s=r(n);return{text:s,label:s,tooltip:s,group:t,icon:`status_${i}`,detailsPath:e}}function Qe(t,e,n){D(t,S,{props:{status:h(e,n),showStatusText:!0}})}export{Ke as mountPipelineStages,Qe as mountStatus,h as statusDetailsFor};
