import {test} from "node:test";
import assert from "node:assert/strict";
import {generateKeyPairSync,verify} from "node:crypto";
import Stripe from "stripe";
import {payments,eligible} from "./payments.mjs";

const id="cs_live_0123456789012345";
const nonce="a".repeat(64);
const secret="whsec_unit_test";
function session(){
 return {id,livemode:true,mode:"payment",metadata:{sku:"folderpal-pro-v2"},currency:"usd",amount_total:2000,
 status:"complete",payment_status:"paid",payment_intent:{id:"pi_sample",livemode:true,status:"succeeded",
 currency:"usd",amount_received:2000,latest_charge:{paid:true,captured:true,refunded:false,amount_refunded:0,disputed:false}}};
}
function fixture(t){
 const {privateKey,publicKey}=generateKeyPairSync("ed25519");
 const s=session();
 const stripe=new Stripe("sk_test_fake");
 let request;
 stripe.checkout.sessions.retrieve=async()=>s;
 stripe.checkout.sessions.create=async options=>{request=options;return {url:"https://checkout.stripe.com/c/pay/mock",livemode:true}};
 const service=payments({stripe,privateKey,webhookSecret:secret,origin:"https://example.invalid",dbPath:":memory:",live:true});
 t.after(()=>service.close());
 return {s,service,publicKey,stripe,request:()=>request};
}

test("only the server specifies the one-time price",async t=>{
 const f=fixture(t);
 await f.service.checkout({amount:1});
 const r=f.request();
 assert.equal(r.mode,"payment");
 assert.equal(r.line_items.length,1);
 assert.equal(r.line_items[0].quantity,1);
 assert.equal(r.line_items[0].price_data.unit_amount,2000);
 assert.equal(r.line_items[0].price_data.currency,"usd");
 assert.equal(r.success_url,"https://example.invalid/success.html#session={CHECKOUT_SESSION_ID}");
});
test("unpaid, wrong price, wrong product, wrong environment and incomplete purchases stay locked",async t=>{
 const {service,s}=fixture(t);
 for(const change of [{mode:"subscription"},{payment_status:"unpaid"},{amount_total:1999},{currency:"eur"},{metadata:{}},{livemode:false},{status:"open"},{payment_intent:null}]){
 Object.assign(s,session(),change);
 assert.equal(eligible(s,true),false);
 await assert.rejects(service.fulfill(id),{status:403});
 }
 await assert.rejects(service.activate({code:"FP-"+"0".repeat(64),nonce}),{status:403});
});
test("payment issues one code and a fresh proof, never a transferable response",async t=>{
 const {service,publicKey}=fixture(t);
 const {code}=await service.fulfill(id);
 assert.deepEqual(await service.fulfill(id),{code});
 const {signature}=await service.activate({code,nonce});
 const valid=(domain,challenge)=>verify(null,Buffer.from(domain+"\nusd\n2000\n"+code+"\n"+challenge),publicKey,Buffer.from(signature,"hex"));
 assert.ok(valid("folderpal-pro-v2",nonce));
 assert.ok(!valid("folderpal-pro-v2","b".repeat(64)));
 assert.ok(!valid("folderpal-pro-test-v2",nonce));
});
test("refunds, disputed charges and failed capture prevent renewals",async t=>{
 const {service,s}=fixture(t);
 const {code}=await service.fulfill(id);
 for(const change of [{amount_refunded:1},{refunded:true},{disputed:true},{captured:false},{paid:false}]){
 s.payment_intent.latest_charge={...session().payment_intent.latest_charge,...change};
 await assert.rejects(service.activate({code,nonce}),{status:403});
 }
});
test("webhooks require valid Stripe signatures and tolerate retries",async t=>{
 const {service,stripe,s}=fixture(t);
 const payload=JSON.stringify({type:"checkout.session.completed",livemode:true,data:{object:s}});
 const header=stripe.webhooks.generateTestHeaderString({payload,secret});
 await assert.rejects(service.webhook(Buffer.from(payload+" "),header),{status:400});
 for(let i=0;i<2;i++)assert.deepEqual(await service.webhook(Buffer.from(payload),header),{received:true});
 assert.ok((await service.fulfill(id)).code.startsWith("FP-"));
});
import {createSite} from "./http.mjs";
async function launch(t,service){
 const server=createSite(service);
 await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
 t.after(()=>server.close());
 const base="http://127.0.0.1:"+server.address().port;
 return (path,body)=>fetch(base+path,body===undefined?{}:{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(body)});
}
test("a site without payment credentials serves Basic and fails closed",async t=>{
 const call=await launch(t);
 const html=await (await call("/")).text();
 assert.match(html,/Buy Pro for \$20/);
 assert.doesNotMatch(html,/trial|offline|on-device/i);
 for(const asset of ["/success.html","/assets/receipt.js","/assets/app.js","/assets/styles.css","/assets/fonts/atkinson-next.ttf"])assert.equal((await call(asset)).status,200);
 for(const file of ["/keys.mjs","/server.mjs","/private/key.pem","/payments.sqlite","/.env"])assert.equal((await call(file)).status,404);
 for(const action of ["checkout","license","activate"])assert.equal((await call("/api/"+action,{})).status,503);
});
test("HTTP purchase and activation always check the original payment",async t=>{
 const {s,service}=fixture(t);
 const call=await launch(t,service);
 assert.equal((await call("/api/checkout",{price:1})).status,200);
 s.payment_status="unpaid";
 assert.equal((await call("/api/license",{session:id,paid:true})).status,403);
 s.payment_status="paid";
 const {code}=await (await call("/api/license",{session:id})).json();
 assert.match(code,/^FP-[0-9a-f]{64}$/);
 const proof=await (await call("/api/activate",{code,nonce})).json();
 assert.equal(proof.signature.length,128);
 s.payment_intent.latest_charge.refunded=true;
 assert.equal((await call("/api/activate",{code,nonce})).status,403);
});
