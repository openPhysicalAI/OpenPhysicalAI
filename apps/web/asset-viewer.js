import * as T from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { disposeModel } from './asset-model.js';

// Format-independent, embeddable host. Plugins own parsing and model resources.
export class AssetViewer {
  constructor(host) {
    this.host=host;this.scene=new T.Scene();
    this.renderer=new T.WebGLRenderer({antialias:true});
    this.renderer.setPixelRatio(Math.min(devicePixelRatio,2));this.renderer.setClearColor(0xf0f4fa);
    this.renderer.domElement.setAttribute('aria-label','3D asset preview canvas');host.append(this.renderer.domElement);
    this.camera=new T.PerspectiveCamera(40,1,.001,100);this.camera.up.set(0,0,1);
    this.controls=new OrbitControls(this.camera,this.renderer.domElement);this.controls.enableDamping=true;
    this.scene.add(new T.HemisphereLight(0xffffff,0x667788,2.5));
    const light=new T.DirectionalLight(0xffffff,3);light.position.set(3,-4,5);this.scene.add(light);
    this.observer=new ResizeObserver(()=>{
      const w=host.clientWidth,h=host.clientHeight;this.renderer.setSize(w,h,false);
      this.camera.aspect=w/Math.max(h,1);this.camera.updateProjectionMatrix();
    });this.observer.observe(host);
    this.renderer.setAnimationLoop(()=>{this.controls.update();this.renderer.render(this.scene,this.camera);});
  }
  setModel(model) { this.clear();this.model=model;this.scene.add(model.root);this.fit(model.focusObjects||model.root); }
  fit(object=this.model?.root) {
    if(!object)return;
    const box=new T.Box3();for(const item of Array.isArray(object)?object:[object])box.union(new T.Box3().setFromObject(item));if(box.isEmpty())return;
    const size=box.getSize(new T.Vector3()).length(),target=box.getCenter(new T.Vector3());
    if(!Number.isFinite(size)||size>1e7)return;
    this.camera.near=Math.max(size/1000,.0001);this.camera.far=Math.max(size*100,10);
    this.camera.position.copy(target).add(new T.Vector3(size*1.1,-size*1.4,size*.9));
    this.camera.updateProjectionMatrix();this.controls.target.copy(target);this.controls.update();
  }
  select(id) {
    this.removeSelection();const object=this.model?.nodes?.find(n=>n.id===id)?.object;
    if(!object)return;
    this.selection=new T.BoxHelper(object,0x526be4);this.scene.add(this.selection);this.fit(object);
  }
  removeSelection() { if(this.selection){this.scene.remove(this.selection);disposeModel(this.selection);this.selection=null;} }
  setVisible(id,visible) { const n=this.model?.nodes?.find(n=>n.id===id);if(n?.object)n.object.visible=visible;this.removeSelection(); }
  setCollision(visible) { this.model?.root.traverse(n=>{if(n.userData.collision)n.visible=visible;}); }
  resetJoints() { for(const j of this.model?.joints||[]){j.value=Math.max(j.min,Math.min(j.max,0));j.apply(j.value);} }
  clear() { this.removeSelection();if(this.model){this.scene.remove(this.model.root);if(this.model.dispose)this.model.dispose();else disposeModel(this.model.root);this.model=null;} }
  dispose() {this.renderer.setAnimationLoop(null);this.observer.disconnect();this.controls.dispose();this.clear();disposeModel(this.scene);this.renderer.dispose();this.renderer.domElement.remove();}
}
