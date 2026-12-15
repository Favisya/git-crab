import{C as S}from"./ci_icon-BbZJ6r2h.js";import{s as l,n as m,a as r,d as F,V as L}from"./_plugin-vue2_normalizer-ZIL4oe8S.js";import{s as g,G as x,m as I}from"./mount-DqCx_vsR.js";import{r as j,c as D,a as R,f as O}from"./ci-services-D4PEqQy4.js";import{e as C}from"./constants-BBHdF6cq.js";import{c as U,f as P}from"./commit-datetime-Duneqs3N.js";import{g as c}from"./index-Bl3U-ksl.js";import{_ as z}from"./modal-AECACf2v.js";import{a as A,_ as M}from"./button-SNNs8IGN.js";import{_ as H,b as V,a as E}from"./disclosure_dropdown-DtBR2zVh.js";import{_ as W}from"./search_box_by_type-Cld3PuuG.js";import{m as Y}from"./merge-Bex07JqE.js";import{c as K}from"./csrf-Bh7WY0j5.js";const Q={data(){return{remainingTime:P(0),remainingTimeIntervalId:null}},mounted(){this.startRemainingTimeInterval()},beforeDestroy(){this.remainingTimeIntervalId&&clearInterval(this.remainingTimeIntervalId)},computed:{isDelayedJob(){return this.job?.scheduled||this.job?.scheduledAt},scheduledTime(){return this.job.scheduled_at||this.job.scheduledAt}},watch:{isDelayedJob(){this.startRemainingTimeInterval()}},methods:{startRemainingTimeInterval(){this.remainingTimeIntervalId&&clearInterval(this.remainingTimeIntervalId),this.isDelayedJob&&(this.updateRemainingTime(),this.remainingTimeIntervalId=setInterval(()=>this.updateRemainingTime(),1e3))},updateRemainingTime(){const t=U(this.scheduledTime);this.remainingTime=P(t)}}},p=c(`fragment Job on CiJob {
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
`);p.definitions=[...new Set([...p.definitions])];const w=c(`#import "../fragments/job.fragment.graphql"

mutation cancelPipelineMiniGraphJob($id: CiBuildID!) {
  jobCancel(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);w.definitions=[...new Set([...w.definitions,...p.definitions])];const b=c(`#import "../fragments/job.fragment.graphql"

mutation playPipelineMiniGraphJob($id: CiProcessableID!) {
  jobPlay(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);b.definitions=[...new Set([...b.definitions,...p.definitions])];const y=c(`#import "../fragments/job.fragment.graphql"

mutation retryPipelineMiniGraphJob($id: CiProcessableID!) {
  jobRetry(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);y.definitions=[...new Set([...y.definitions,...p.definitions])];const v=c(`#import "../fragments/job.fragment.graphql"

mutation unschedulePipelineMiniGraphJob($id: CiBuildID!) {
  jobUnschedule(input: { id: $id }) {
    job {
      ...Job
    }
    errors
  }
}
`);v.definitions=[...new Set([...v.definitions,...p.definitions])];const X={name:"JobActionModal",i18n:{title:l("PipelineGraph|Are you sure you want to run %{jobName}?"),confirmationText:l("PipelineGraph|Do you want to continue?"),actionCancel:{text:r("Cancel")}},components:{GlModal:z},model:{prop:"visible",event:"change"},props:{customMessage:{type:String,required:!0},visible:{type:Boolean,required:!1,default:!1},jobName:{type:String,required:!0}},emits:["change","confirm"],computed:{modalText(){return{confirmButton:{text:g(r("Yes, run %{jobName}"),{jobName:this.jobName})},title:g(this.$options.i18n.title,{jobName:this.jobName})}}}};var Z=function(){var e=this,n=e._self._c;return n("gl-modal",{attrs:{"modal-id":"job-action-modal","action-cancel":e.$options.i18n.actionCancel,"action-primary":e.modalText.confirmButton,title:e.modalText.title,visible:e.visible},on:{primary:function(i){return e.$emit("confirm")},change:function(i){return e.$emit("change",i)}}},[n("div",[n("p",[e._v(e._s(e.customMessage))]),n("span",[e._v(e._s(e.$options.i18n.confirmationText))])])])},ee=[],te=m(X,Z,ee);const ne=te.exports,u={errors:{cancelJob:l("Pipeline|There was a problem canceling the job."),playJob:l("Pipeline|There was a problem running the job."),retryJob:l("Pipeline|There was a problem running the job again."),unscheduleJob:l("Pipeline|There was a problem unscheduling the job.")}},ie={name:"JobActionButton",JOB_ACTIONS:{cancel:{dataName:"jobCancel",error:u.errors.cancelJob,mutation:w},play:{dataName:"jobPlay",error:u.errors.playJob,mutation:b},stop:{dataName:"jobPlay",error:u.errors.playJob,mutation:b},retry:{dataName:"jobRetry",error:u.errors.retryJob,mutation:y},"time-out":{dataName:"jobUnschedule",error:u.errors.unscheduleJob,mutation:v}},i18n:u,components:{GlButton:M,GlIcon:F,GlLoadingIcon:A,JobActionModal:ne},directives:{GlTooltip:x},props:{jobId:{type:String,required:!0},jobAction:{type:Object,required:!0},jobName:{type:String,required:!0},disabled:{type:Boolean,required:!1,default:!1}},emits:["job-action-executed"],data(){return{isLoading:!1,showConfirmationModal:!1}},computed:{actionType(){return this.jobAction.icon},hasConfirmationModal(){return this.jobAction?.confirmationMessage!==null}},methods:{onActionButtonClick(){this.hasConfirmationModal?this.showConfirmationModal=!0:this.executeJobAction()},async executeJobAction(){const t=this.$options.JOB_ACTIONS[this.actionType];try{this.isLoading=!0;const{data:{[t.dataName]:{errors:e}}}=await this.$apollo.mutate({mutation:t.mutation,variables:{id:this.jobId},context:{featureCategory:"continuous_integration"}});e.length&&j(this.$options.name,new Error(e.join(", ")))}catch(e){D({message:t.error}),j(this.$options.name,e)}finally{this.isLoading=!1,this.$emit("job-action-executed")}}}};var oe=function(){var e=this,n=e._self._c;return n("div",[n("gl-button",{directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.viewport.left",modifiers:{viewport:!0,left:!0}}],staticClass:"gl-h-6 gl-w-6 !gl-rounded-full !gl-p-0",attrs:{title:e.jobAction.title,"aria-label":e.jobAction.title,disabled:e.isLoading||e.disabled,size:"small","data-testid":"ci-action-button"},on:{click:function(i){return i.preventDefault(),e.onActionButtonClick.apply(null,arguments)}}},[e.isLoading?n("gl-loading-icon",{attrs:{size:"sm"}}):n("gl-icon",{attrs:{name:e.jobAction.icon,size:12}})],1),e.hasConfirmationModal?n("job-action-modal",{attrs:{"job-name":e.jobName,"custom-message":e.jobAction.confirmationMessage},on:{confirm:e.executeJobAction},model:{value:e.showConfirmationModal,callback:function(i){e.showConfirmationModal=i},expression:"showConfirmationModal"}}):e._e()],1)},se=[],ae=m(ie,oe,se);const k=ae.exports,re={name:"JobNameComponent",components:{CiIcon:S},props:{name:{type:String,required:!0},status:{type:Object,required:!0},iconSize:{type:Number,required:!1,default:16}}};var le=function(){var e=this,n=e._self._c;return n("span",{staticClass:"gl-flex gl-items-center"},[n("ci-icon",{staticClass:"gl-leading-0",attrs:{size:e.iconSize,status:e.status,"show-tooltip":!1,"use-link":!1}}),n("span",{staticClass:"gl-line-clamp-2 gl-pl-3 gl-text-left gl-wrap-anywhere",attrs:{title:e.name}},[e._v(" "+e._s(e.name)+" ")])],1)},ce=[],de=m(re,le,ce);const ue=de.exports,pe={name:"JobDropdownItem",components:{JobActionButton:k,JobNameComponent:ue,GlDisclosureDropdownItem:H},directives:{GlTooltip:x},mixins:[Q],props:{job:{type:Object,required:!0}},emits:["job-action-executed"],computed:{hasJobAction(){return!!(this.status?.action?.id&&this.status?.action?.icon)},item(){return{text:this.job.name,href:this.status?.detailsPath||this.status?.deploymentDetailsPath||""}},status(){return this.job.detailedStatus||this.job.status},isFailed(){return this.status?.group==="failed"},tooltipText(){const t=R(this.status?.tooltip);return this.isDelayedJob?g(t,{remainingTime:this.remainingTime}):t},hasUnauthorizedManualAction(){return!this.status?.action&&this.status?.group==="manual"},unauthorizedManualAction(){return{title:r("You are not authorized to run this manual job"),icon:this.status?.label?.split(" ")[1],confirmationMessage:null}}}};var me=function(){var e=this,n=e._self._c;return n("gl-disclosure-dropdown-item",{staticClass:"ci-job-component",class:{"ci-job-item-failed":e.isFailed},attrs:{item:e.item,"data-testid":"ci-job-item"},scopedSlots:e._u([{key:"list-item",fn:function(){return[n("div",{staticClass:"-gl-my-2 gl-flex gl-items-center gl-justify-between"},[n("job-name-component",{directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.viewport.left",modifiers:{viewport:!0,left:!0}}],attrs:{title:e.tooltipText,name:e.job.name,status:e.status,"data-testid":"job-name"}}),e.hasJobAction?n("job-action-button",{staticClass:"gl-ml-6",attrs:{"job-id":e.job.id,"job-action":e.status.action,"job-name":e.job.name},on:{"job-action-executed":function(i){return e.$emit("job-action-executed")}}}):e._e(),e.hasUnauthorizedManualAction?n("job-action-button",{staticClass:"gl-ml-6",attrs:{disabled:"","job-id":e.job.id,"job-action":e.unauthorizedManualAction,"job-name":e.job.name}}):e._e()],1)]},proxy:!0}])})},ge=[],be=m(pe,me,ge);const q=be.exports,$=c(`# @feature_category: continuous_integration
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
`);$.definitions=[...new Set([...$.definitions])];const J=c(`# @feature_category: continuous_integration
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
`);J.definitions=[...new Set([...J.definitions])];const he=12,fe={name:"PipelineStageDropdown",components:{CiIcon:S,GlButton:M,GlDisclosureDropdown:E,GlDisclosureDropdownGroup:V,GlLoadingIcon:A,GlSearchBoxByType:W,JobDropdownItem:q},directives:{GlTooltip:x},props:{isMergeTrain:{type:Boolean,required:!1,default:!1},stage:{type:Object,required:!0}},emits:["job-action-executed","mini-graph-stage-click"],data(){return{isDropdownOpen:!1,stageJobs:[],search:"",isSubscribed:!1}},apollo:{stageJobs:{fetchPolicy:O.CACHE_AND_NETWORK,query:$,variables(){return{id:this.stage.id}},skip(){return!this.isDropdownOpen},update(t){return t?.ciPipelineStage?.jobs?.nodes||[]},result({data:t}){this.isDropdownOpen&&!this.isSubscribed&&t?.ciPipelineStage&&this.subscribeToJobUpdates()},error(t){D({message:l("Pipelines|There was a problem fetching the pipeline stage jobs.")}),j(this.$options.name,t)}}},computed:{dropdownHeaderText(){return g(r("Stage: %{stageName}"),{stageName:this.stage.name})},dropdownTooltipTitle(){return this.isDropdownOpen?"":`${this.stage.name}: ${this.stage.detailedStatus.tooltip}`},failedJobs(){return this.stageJobs.filter(t=>t.detailedStatus.group===C)},failedJobsGroup(){return{name:l("Pipelines|Failed jobs"),items:this.failedJobs.map(({name:t})=>({text:t}))}},hasFailedJobs(){return!!this.failedJobs.length},hasPassedJobs(){return!!this.passedJobs.length},isLoading(){return this.$apollo.queries.stageJobs.loading},passedJobs(){return this.stageJobs.filter(t=>t.detailedStatus.group!==C)},searchedJobs(){return this.stageJobs.filter(t=>t.name.toLowerCase().includes(this.search.toLowerCase()))},searchVisible(){return!this.isLoading&&this.stageJobs.length>he}},watch:{isDropdownOpen(t){t||this.unsubscribeFromJobUpdates()}},beforeDestroy(){this.unsubscribeFromJobUpdates()},methods:{onShowDropdown(){this.isDropdownOpen=!0,this.$emit("mini-graph-stage-click")},onHideDropdown(){this.isDropdownOpen=!1,this.search=""},subscribeToJobUpdates(){!this.stage.id||this.isSubscribed||(this.isSubscribed=!0,this.jobSubscription=this.$apollo.queries.stageJobs.subscribeToMore({document:J,variables:{stageId:this.stage.id},updateQuery:(t,{subscriptionData:e})=>{const n=e.data.ciStageUpdated;return t?.ciPipelineStage?{...t,ciPipelineStage:{...t.ciPipelineStage,jobs:{...t.ciPipelineStage.jobs,nodes:t.ciPipelineStage.jobs.nodes.map(i=>i.name===n.name?Y({},i,n):i)}}}:t}}))},unsubscribeFromJobUpdates(){this.jobSubscription&&(this.jobSubscription?.unsubscribe(),this.isSubscribed=!1,this.jobSubscription=null)},stageAriaLabel(t){return g(r("View Stage: %{title}"),{title:t})}}};var _e=function(){var e=this,n=e._self._c;return n("gl-disclosure-dropdown",{attrs:{"data-testid":"pipeline-mini-graph-dropdown","aria-label":e.stageAriaLabel(e.stage.name),"fluid-width":""},on:{hidden:e.onHideDropdown,shown:e.onShowDropdown},scopedSlots:e._u([{key:"toggle",fn:function({accessibilityAttributes:i}){return[n("gl-button",e._b({directives:[{name:"gl-tooltip",rawName:"v-gl-tooltip.hover",value:e.dropdownTooltipTitle,expression:"dropdownTooltipTitle",modifiers:{hover:!0}}],staticClass:"!gl-rounded-full",attrs:{"data-testid":"pipeline-mini-graph-dropdown-toggle",title:e.dropdownTooltipTitle,variant:"link"}},"gl-button",i,!1),[n("ci-icon",{attrs:{status:e.stage.detailedStatus,"show-tooltip":!1,"use-link":!1}})],1)]}},{key:"header",fn:function(){return[n("div",{staticClass:"gl-border-b gl-flex gl-min-h-8 gl-items-center !gl-p-4 gl-text-sm gl-font-bold gl-leading-1 gl-border-b-solid",attrs:{"data-testid":"pipeline-stage-dropdown-menu-title"}},[n("span",[e._v(e._s(e.dropdownHeaderText))])]),e.searchVisible?n("gl-search-box-by-type",{staticClass:"pipeline-mini-graph-search",attrs:{borderless:""},model:{value:e.search,callback:function(i){e.search=i},expression:"search"}}):e._e()]},proxy:!0},{key:"footer",fn:function(){return[!e.isLoading&&e.isMergeTrain?n("div",{staticClass:"gl-border-t gl-px-4 gl-py-3 gl-text-sm gl-text-subtle",attrs:{"data-testid":"merge-train-message"}},[e._v(" "+e._s(e.s__("Pipeline|Merge train pipeline jobs can not be retried"))+" ")]):e._e()]},proxy:!0}])},[e.isLoading?n("div",{staticClass:"gl-flex gl-gap-3 gl-px-4 gl-py-3"},[n("gl-loading-icon",{attrs:{size:"sm"}}),n("span",{staticClass:"gl-leading-normal"},[e._v(e._s(e.__("Loading…")))])],1):n("ul",{staticClass:"gl-m-0 gl-w-34 gl-overflow-y-auto gl-p-0",attrs:{"data-testid":"pipeline-mini-graph-dropdown-menu-list"},on:{click:function(i){i.stopPropagation()}}},[e.search?[e.searchedJobs.length?n("gl-disclosure-dropdown-group",{key:"searched-jobs",attrs:{"data-testid":"searched-jobs"}},e._l(e.searchedJobs,function(i){return n("job-dropdown-item",{key:i.id+"searched",attrs:{job:i},on:{"job-action-executed":function(o){return e.$emit("job-action-executed")}}})}),1):e._e()]:[e.hasFailedJobs?n("gl-disclosure-dropdown-group",{key:"failed-jobs",staticClass:"gl-text-left",attrs:{group:e.failedJobsGroup,"data-testid":"failed-jobs"}},e._l(e.failedJobs,function(i){return n("job-dropdown-item",{key:i.id,attrs:{job:i},on:{"job-action-executed":function(o){return e.$emit("job-action-executed")}}})}),1):e._e(),e.hasPassedJobs?n("gl-disclosure-dropdown-group",{key:"passed-jobs",attrs:{bordered:e.hasFailedJobs,"data-testid":"passed-jobs"}},e._l(e.passedJobs,function(i){return n("job-dropdown-item",{key:i.id,attrs:{job:i},on:{"job-action-executed":function(o){return e.$emit("job-action-executed")}}})}),1):e._e()]],2)])},je=[],we=m(fe,_e,je);const N=we.exports,ye={name:"PipelineStages",components:{PipelineStageDropdown:N},props:{isMergeTrain:{type:Boolean,required:!1,default:!1},stages:{type:Array,required:!0}},emits:["job-action-executed","mini-graph-stage-click"]};var ve=function(){var e=this,n=e._self._c;return n("div",{staticClass:"gl-contents gl-align-middle"},e._l(e.stages,function(i){return n("div",{key:i.id,staticClass:"pipeline-mini-graph-stage-container dropdown gl-my-1 gl-mr-2 gl-inline-flex gl-align-middle"},[n("pipeline-stage-dropdown",{attrs:{stage:i,"is-merge-train":e.isMergeTrain},on:{"job-action-executed":function(o){return e.$emit("job-action-executed")},"mini-graph-stage-click":function(o){return e.$emit("mini-graph-stage-click")}}})],1)}),0)},$e=[],Je=m(ye,ve,$e);const Se=Je.exports,xe=["running","pending","canceling","failed","canceled","manual","warning","success","created","scheduled","skipped"];function Te({status:t,playable:e},n){return t==="manual"&&e?{id:n,icon:"play",title:r("Run"),confirmationMessage:null}:t==="scheduled"?{id:n,icon:"time-out",title:r("Unschedule"),confirmationMessage:null}:["pending","running"].includes(t)?{id:n,icon:"cancel",title:r("Cancel job"),confirmationMessage:null}:["failed","canceled","success"].includes(t)?{id:n,icon:"retry",title:r("Retry job"),confirmationMessage:null}:null}function Ce(t,e,n){if(t.external){const s=/^https?:\/\//i.test(t.target_url)?t.target_url:null,a=h(t.status,s);return t.description&&(a.label=t.description),a}const i=String(t.id),o=h(t.status,`${e}/-/jobs/${i}`);return n?o.action=Te(t,i):t.status==="manual"&&(o.label="manual play action (not allowed)"),o}async function Pe(t,e){const n=await fetch("/api/graphql",{method:"POST",signal:e,headers:{"Content-Type":"application/json","X-CSRF-Token":K.token},body:JSON.stringify({query:"mutation($id: CiBuildID!) { jobUnschedule(input: { id: $id }) { job { id } errors } }",variables:{id:t}})});if(!n.ok)throw new Error(`HTTP ${n.status}`);const{data:i,errors:o}=await n.json(),s=i?.jobUnschedule,a=o?.[0]?.message??s?.errors?.[0];if(a||!s?.job)throw new Error(a??r("There was a problem unscheduling the job."));return s.job}function Ie({jobs:t,can_manage:e},n){const i=new Map;for(const o of t){i.has(o.stage)||i.set(o.stage,{jobs:[],states:new Set});const s=i.get(o.stage);s.states.add(o.status==="failed"&&o.allow_failure?"warning":o.status);const a=String(o.id),d=Ce(o,n,e);s.jobs.push({id:a,name:o.name,detailedStatus:d,scheduledAt:o.scheduled_at})}return[...i].map(([o,s])=>{const a=xe.find(d=>s.states.has(d))??"created";return{name:o,id:o,jobs:s.jobs,detailedStatus:h(a)}})}function De(t,e){return{extends:Se,components:{PipelineStageDropdown:{extends:N,components:{JobDropdownItem:{extends:q,components:{JobActionButton:{extends:k,methods:{async executeJobAction(){this.isLoading=!0;try{this.actionType==="time-out"?await Pe(`gid://gitlab/Ci::Build/${this.jobId}`):await t(this.jobId,this.actionType),this.$emit("job-action-executed")}catch(i){e(i)}finally{this.isLoading=!1}}}}}}},computed:{isLoading(){return!1}},watch:{"stage.jobs":{immediate:!0,handler(i){this.stageJobs=i}}},methods:{__:r,s__:l}}}}}async function Ve(t,{projectPath:e,load:n,runAction:i,onRefresh:o,onError:s}){const a=L.observable({stages:[]});let d=0;const f=async _=>{const G=++d,T=await n();G===d&&(a.stages=Ie(T,e),_&&await o(T.status))};await f(!1);const B=De(i,s);I(t,{render(_){return _(B,{props:{stages:a.stages},on:{"job-action-executed":()=>f(!0).catch(s),"mini-graph-stage-click":()=>f(!1).catch(s)}})}})}const Ae={created:["Created","created"],waiting_for_resource:["Waiting for resource","pending"],waiting_for_callback:["Waiting for callback","pending"],preparing:["Preparing","preparing"],pending:["Pending","pending"],running:["Running","running"],success:["Passed","success"],failed:["Failed","failed"],canceling:["Canceling","canceled"],canceled:["Canceled","canceled"],skipped:["Skipped","skipped"],warning:["Passed with warnings","warning"],manual:["Manual","manual"],scheduled:["Scheduled","scheduled"]};function h(t,e){const[n,i]=Ae[t]??[t,"notfound"],o=r(n);return{text:o,label:o,tooltip:o,group:t,icon:`status_${i}`,detailsPath:e}}function Ee(t,e,n){I(t,S,{props:{status:h(e,n),showStatusText:!0}})}export{q as J,Se as P,Ee as a,Ce as j,Ve as m,h as s,Pe as u};
