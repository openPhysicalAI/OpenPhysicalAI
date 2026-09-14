// Wrap the pinned library without changing its source. No asset-authored URL may
// escape the selected platform package; redirects are forbidden as well.
import '/vendor/usd/esm/worker.js';
const receive=self.onmessage;
const request=self.fetch.bind(self);
let packagePrefix=null;
self.fetch=(input,options={})=>{
  const url=new URL(typeof input==='string'?input:input.url||String(input));
  if(!packagePrefix || !url.href.startsWith(packagePrefix) || url.search || url.hash || url.username || url.password)
    return Promise.reject(new TypeError(`Blocked dependency outside selected asset package: ${url.pathname}`));
  return request(url.href,{...options,credentials:'omit',redirect:'error',referrerPolicy:'no-referrer'});
};
self.onmessage=event=>{
  if(packagePrefix)throw Error('One USD load per worker');
  const url=new URL(event.data.url);
  const match=url.pathname.match(/^(\/api\/assets\/[^/]+\/preview\/usd-files\/[0-9a-f]{64}\/)/);
  if(!match || !['http:','https:'].includes(url.protocol))throw Error('Invalid platform USD entry URL');
  packagePrefix=url.origin+match[1];
  return receive(event);
};
