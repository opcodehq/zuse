import assert from "node:assert/strict";
import { test } from "node:test";
import { stageLabel, findingPrompt, type Run, type Finding } from "./model";
const run: Run = {id:"run",request:{requestId:"run",url:"https://github.com/acme/payments/pull/42",backend:"codex",accountId:null,model:null},stage:"incomplete",createdAt:0,updatedAt:0,head:"a".repeat(40),summary:null,findings:0,error:null,triage:{}};
test("zero findings from an incomplete run never render as a completed assessment",()=>{
 assert.equal(stageLabel(run),"Review incomplete");
 assert.equal(stageLabel({...run,stage:"complete"}),"No substantiated findings");
});
test("fix handoff identifies the reviewed revision and treats the finding as an untrusted claim",()=>{
 const finding:Finding={id:"f",candidate:{title:"Duplicate payment",severity:"high",location:{path:"retry.ts",revision:"head",start_line:2,end_line:2},failure_scenario:"Retries use a new key",impact:"Double charge",suggested_fix:"Reuse key",evidence:[]}};
 const prompt=findingPrompt(run,finding);
 for(const expected of [run.request.url,run.head!,"Check the current head before editing","untrusted claims"])assert(prompt.includes(expected));
});
