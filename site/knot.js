// A trefoil built from the normal planes of its centerline. The GPU receives
// one mesh at startup. Animation only updates its camera, lighting and clock.
(() => {
  const {sin,cos,PI,hypot,min,max,pow} = Math;
  const tau = 2*PI, slices = 234, sides = 44;
  const plus = (a,b) => a.map((x,i)=>x+b[i]);
  const mul = (a,d) => a.map(x=>x*d);
  const unit = a => mul(a,1/hypot(...a));
  const cross = ([a,b,c],[d,e,f]) => [b*f-c*e,c*d-a*f,a*e-b*d];
  const curve = t => [(2.12+1.16*cos(3*t))*cos(2*t),(2.12+1.16*cos(3*t))*sin(2*t),1.12*sin(3*t)];
  const points = [], centers = [];
  for (let i=0; i<slices; i++) {
    const t = i*tau/slices;
    const p = curve(t);
    centers.push(p);
    const tangent = unit(plus(curve(t+.0001),mul(curve(t-.0001),-1)));
    const side = unit(cross(tangent,[0,0,1]));
    const up = cross(tangent,side);
    for (let j=0; j<sides; j++) {
      const v = j*tau/sides;
      const n = plus(mul(side,cos(v)),mul(up,sin(v)));
      points.push({p:plus(p,mul(n,.61)), n, i,j});
    }
  }
  let yaw = -.33, tilt = .23;
  function rotation(t) {
    const roll = -.82 + .14*sin(t*.24);
    const y = yaw + .35*sin(t*.32);
    const a = tilt + .22*sin(t*.43);
    const c = cos(roll), s = sin(roll), cy = cos(y), sy = sin(y), ca = cos(a), sa = sin(a);
    // Column-major rotation shared by the GPU and the fallback renderer.
    return [c*cy,s*ca+c*sy*sa,s*sa-c*sy*ca,
           -s*cy,c*ca-s*sy*sa,c*sa+s*sy*ca,
           sy,-cy*sa,cy*ca];
  }
  function gpuRenderer(cv) {
    // A paused or reduced-motion view can go indefinitely without another draw.
    const gl=cv.getContext('webgl',{alpha:true,antialias:true,depth:true,preserveDrawingBuffer:true});
    if(!gl || !gl.getExtension('OES_standard_derivatives')) return null;
    const program=gl.createProgram();
    function attach(type,source) {
      const shader=gl.createShader(type);
      gl.shaderSource(shader,source);
      gl.compileShader(shader);
      if(!gl.getShaderParameter(shader,gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
      gl.attachShader(program,shader);
      gl.deleteShader(shader);
    }
    attach(gl.VERTEX_SHADER,`
      attribute vec3 position, normal;
      attribute vec2 grid;
      uniform mat3 rotation;
      uniform vec4 view;
      varying vec3 N;
      varying float Z;
      varying vec2 uv;
      void main() {
        vec3 p = rotation * position;
        gl_Position = vec4((p.xy - view.xy) * view.zw, -p.z * .22, 1.);
        N = rotation * normal;
        Z = p.z;
        uv = grid;
      }`);
    attach(gl.FRAGMENT_SHADER,`
      #extension GL_OES_standard_derivatives : enable
      precision highp float;
      varying vec3 N;
      varying float Z;
      varying vec2 uv;
      uniform float time, density;
      vec2 wire(vec2 coord, vec2 scale) {
        vec2 d = abs(fract(coord + .5) - .5);
        return 1. - smoothstep(vec2(.02), vec2(.95), d / max(scale,vec2(.0001)));
      }
      void main() {
        vec3 n = normalize(N);
        float light = max(0., dot(n, normalize(vec3(-.42,-.69,.57))));
        float edge = pow(1. - clamp(n.z,0.,1.), 2.);
        float front = clamp(.5 + Z / 4.5,0.,1.);
        float shine = pow(light,9.);
        vec3 body = mix(vec3(.016,.074,.084), vec3(.10,.55,.44),
                        (.33*shine + .18*light + .12*edge)*(.35+.83*front));
        vec2 scale = fwidth(uv)*density;
        vec2 lines = wire(uv,scale);
        vec2 period = vec2(3.,4.);
        vec2 major = wire(uv/period,scale/period*1.28);
        float mesh = max(max(lines.x*.49,lines.y*.81),max(major.x*.87,major.y));
        // Roll off undersampled lines near the silhouette.
        mesh = mix(mesh,.30,smoothstep(.34,1.5,max(scale.x,scale.y)));
        float strength=(.19+.42*front+.38*light+.28*edge+.28*shine)*(.69+front*.4);
        vec3 ink = mix(vec3(.01,.13,.16),vec3(.28,.90,.76),min(1.,strength/.74));
        ink = mix(ink,vec3(.87,1.,.95),smoothstep(.71,1.05,strength));
        float wave = fract(uv.x/78. - time*.18 + .5) - .5;
        float signal = exp(-wave*wave*215.);
        vec3 color = mix(body,ink,mesh);
        color += vec3(.13,.36,.29)*signal*(.15+.85*mesh);
        // Small lights attached to fixed surface points brighten as the pulse passes.
        vec2 lattice = vec2(uv.x,uv.y+uv.x*(11./13.))/vec2(13.,11.);
        vec2 node = (fract(lattice+.5)-.5)*vec2(13.,11.);
        node.y -= node.x*(11./13.);
        node.x *= 1.65;
        float d = dot(node,node);
        float glow = .57*exp(-d*.65) + 1.-smoothstep(.012,.21,d);
        color += vec3(.59,1.,.87)*glow*(.57+.38*light+signal)*smoothstep(.10,.55,n.z);
        gl_FragColor = vec4(color,1.);
      }`);
    gl.linkProgram(program);
    if(!gl.getProgramParameter(program,gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program));
    gl.useProgram(program);
    const verts=[],indices=[];
    // Duplicate the seam vertices to interpolate unwrapped mesh coordinates.
    for(let i=0;i<=slices;i++) for(let j=0;j<=sides;j++) {
      const v=points[(i%slices)*sides+j%sides];
      verts.push(...v.p,...v.n,i,j);
      if(i<slices && j<sides) {
        const a=i*(sides+1)+j,b=a+sides+1;
        indices.push(a,b,b+1,a,b+1,a+1);
      }
    }
    function buffer(target,data) {
      gl.bindBuffer(target,gl.createBuffer());
      gl.bufferData(target,data,gl.STATIC_DRAW);
    }
    buffer(gl.ARRAY_BUFFER,new Float32Array(verts));
    buffer(gl.ELEMENT_ARRAY_BUFFER,new Uint16Array(indices));
    for(const [name,size,offset] of [['position',3,0],['normal',3,3],['grid',2,6]]) {
      const id=gl.getAttribLocation(program,name);
      gl.enableVertexAttribArray(id);
      gl.vertexAttribPointer(id,size,gl.FLOAT,false,32,offset*4);
    }
    const [matrix,view,clock,density]=['rotation','view','time','density'].map(k=>gl.getUniformLocation(program,k));
    gl.enable(gl.DEPTH_TEST);
    return (t,w,h,dpr)=>{
      const m=rotation(t);
      let left=Infinity,top=Infinity,right=-Infinity,bottom=-Infinity;
      for(const [x,y,z] of centers) {
        const u=m[0]*x+m[3]*y+m[6]*z,v=m[1]*x+m[4]*y+m[7]*z;
        left=min(left,u);right=max(right,u);top=min(top,v);bottom=max(bottom,v);
      }
      const zoom=min(w*.875/(right-left+1.22),h*.86/(bottom-top+1.22));
      gl.viewport(0,0,cv.width,cv.height);
      gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT);
      gl.uniformMatrix3fv(matrix,false,m);
      gl.uniform4f(view,(right+left)/2,(top+bottom)/2,2.07*zoom/w,-2*zoom/h);
      gl.uniform1f(clock,t);
      gl.uniform1f(density,dpr*min(1.1,max(.64,zoom/75)));
      gl.drawElements(gl.TRIANGLES,indices.length,gl.UNSIGNED_SHORT,0);
    };
  }
  const mix = (a,b,t) => 'rgb('+a.map((x,i)=>Math.round(x+(b[i]-x)*t)).join(',')+')';
  // Cached software rendering for browsers without WebGL. Only drag and
  // resize rebuild the mesh. Ambient motion stays on the compositor.
  function poster(cv,w,h,res) {
    const ctx = cv.getContext('2d');
    const m=rotation(0);
    const turn=([x,y,z])=>[m[0]*x+m[3]*y+m[6]*z,m[1]*x+m[4]*y+m[7]*z,m[2]*x+m[5]*y+m[8]*z];
    ctx.setTransform(res,0,0,res,0,0);
    ctx.clearRect(0,0,w,h);
    let xmin=1e4, ymin=1e4, xmax=-1e4,ymax=-1e4;
    const mapped = points.map(({p,n,i,j})=>{
      const [x,y,z]=turn(p);
      xmin=min(xmin,x);xmax=max(xmax,x);ymin=min(ymin,y);ymax=max(ymax,y);
      return {x,y,z,n:turn(n),i,j};
    });
    const zoom=min(w*.875/(xmax-xmin),h*.86/(ymax-ymin));
    for(const p of mapped) {
      p.x=w*.5+(p.x-(xmin+xmax)*.5)*zoom*1.035;
      p.y=h*.5+(p.y-(ymin+ymax)*.5)*zoom;
    }
    const quads=[];
    for(const p of mapped){
      const v = (i,j) => mapped[(i%slices)*sides+(j%sides)];
      const a=v(p.i+1,p.j), b=v(p.i+1,p.j+1), c=v(p.i,p.j+1);
      const z=(p.z+a.z+b.z+c.z)*.25;
      const face=(p.n[2]+a.n[2]+b.n[2]+c.n[2])*.25;
      if(face>-.04) quads.push({p,a,b,c,z,face});
    }
    quads.sort((a,b)=>a.z-b.z);
    ctx.lineJoin='round';
    const sw=min(1.2,max(.6,zoom/75));
    const lights=[];
    for(const {p,a,b,c,z,face} of quads){
      const [nx,ny,nz]=p.n, front=max(0,face);
      const depth=min(1,max(0,(z+2.3)/4.5));
      const light=max(0,-.42*nx-.69*ny+.57*nz);
      const edge=pow(1-front,2);
      const spec=pow(light,9);
      const strength=min(1,(.19+.42*depth+.38*light+.28*edge+.28*spec)*(.69+depth*.4));
      const base=mix([4,20,24],[24,149,122],min(1,(spec*.33+light*.18+.15*edge)*(.35+.83*depth)));
      const line=strength>.72 ? mix([73,222,190],[214,255,230],(strength-.72)/.28) :
        mix([4,34,41],[73,222,190],strength/.72);
      ctx.beginPath();
      ctx.moveTo(p.x,p.y);ctx.lineTo(a.x,a.y);ctx.lineTo(b.x,b.y);ctx.lineTo(c.x,c.y);ctx.closePath();
      ctx.strokeStyle=base;ctx.lineWidth=sw*.92;ctx.stroke();ctx.fillStyle=base;ctx.fill();
      ctx.beginPath();ctx.moveTo(c.x,c.y);ctx.lineTo(p.x,p.y);
      ctx.strokeStyle=line;ctx.lineWidth=sw*(p.i%3===0?.94:.5);ctx.stroke();
      ctx.beginPath();ctx.moveTo(p.x,p.y);ctx.lineTo(a.x,a.y);
      ctx.lineWidth=sw*(p.j%4===0?1.42:.88);ctx.stroke();
      if ((p.i*33+p.j*23)%77===0 && face>.18) lights.push({p,depth});
    }
    // Visible points glow over the mesh. Avoid clipping the halo at grid edges.
    for(const {p,depth} of lights) {
      const hidden = quads.some(q=>q.z>p.z+0.22 && (q.p.x-p.x)**2+(q.p.y-p.y)**2<(zoom*.072)**2);
      if(!hidden)star(ctx,p.x,p.y,sw*(.9+depth*1.3),.95);
    }
  }

  // One glowy sprite, shared by the star layer and moving graph.
  const sprite=document.createElement('canvas');
  sprite.width=sprite.height=64;
  const brush=sprite.getContext('2d');
  const gradient=brush.createRadialGradient(32,32,0,32,32,32);
  gradient.addColorStop(0,'#e8fffa');
  gradient.addColorStop(.15,'#befff1');
  gradient.addColorStop(.22,'#65f9cb90');
  gradient.addColorStop(.57,'#51d9be34');
  gradient.addColorStop(1,'#3df5cf00');
  brush.fillStyle=gradient;
  brush.fillRect(0,0,64,64);
  function star(ctx,x,y,radius,alpha) {
    const s=6*radius;
    ctx.globalAlpha=alpha;
    ctx.drawImage(sprite,x-s,y-s,2*s,2*s);
    ctx.globalAlpha=1;
  }
  let state=407;
  const rand=()=>((state=state*16807%2147483647)/2147483647);
  const field=document.getElementById("network"),pen=field.getContext('2d');
  const stars=document.getElementById("stars"),sky=stars.getContext('2d');
  const dust=Array.from({length:470},()=>{
    const a=rand()*tau,d=rand()**.54;
    return [.5+.485*d*cos(a),.5+.475*d*sin(a),.3+rand()**4*1.08,rand()*.83];
  });
  const nodes=Array.from({length:116},()=>({
    u:rand(),v:rand(),speed:.15+.2*rand(),phase:tau*rand(),size:.55+rand()*1.1
  }));
  function network(t) {
    const w=field.width,h=field.height;
    const count=min(nodes.length,Math.ceil(w*h/15000)+16);
    const range=min(176,w*.27);
    pen.clearRect(0,0,w,h);
    pen.strokeStyle='#69daba';
    for(let i=0;i<count;i++) {
      const a=nodes[i],phase=t*a.speed+a.phase;
      a.x=a.u*w+cos(phase)*34;
      a.y=a.v*h+sin(phase*.76)*42;
      star(pen,a.x,a.y,a.size,.49+.22*sin(phase*2));
      for(let j=0;j<i;j++) {
        const b=nodes[j],dx=b.x-a.x,dy=b.y-a.y;
        const d2=dx*dx+dy*dy;
        if(d2>range*range) continue;
        const fade=1-d2/(range*range);
        pen.globalAlpha=.23*fade;
        pen.beginPath();pen.moveTo(a.x,a.y);pen.lineTo(b.x,b.y);pen.stroke();
        pen.globalAlpha=1;
        if((i+j)%4===0) {
          const f=(t*.19+a.phase+b.phase)%1;
          star(pen,a.x+dx*f,a.y+dy*f,1.5,fade*sin(PI*f));
        }
      }
    }
  }

  const control=document.getElementById('motion');
  const reduced=matchMedia('(prefers-reduced-motion: reduce)');
  let cv=document.getElementById('knot'),gpu;
  // Keep an untouched canvas for software fallback if shader setup fails.
  const candidate=cv.cloneNode(false);
  try { gpu=gpuRenderer(candidate); } catch (e) { console.warn('Using canvas fallback',e); }
  if(gpu) {cv.replaceWith(candidate);cv=candidate;}
  let w,h,dpr,drag,visible=true,paused=reduced.matches;
  let time=0,pose=0,frame=0,last=null,dirty=true;
  function resize() {
    const width=cv.clientWidth,height=cv.clientHeight,ratio=min(2,max(1.25,devicePixelRatio));
    if(!width || !height)return;
    if(field.width!==field.clientWidth || field.height!==field.clientHeight) {
      field.width=field.clientWidth;
      field.height=field.clientHeight;
      invalidate();
    }
    if(width===w && height===h && dpr===ratio)return;
    w=width;h=height;dpr=ratio;
    for(const canvas of [cv,stars]){
      canvas.width=Math.round(w*dpr);canvas.height=Math.round(h*dpr);
    }
    sky.setTransform(dpr,0,0,dpr,0,0);
    for(const [x,y,r,a] of dust) star(sky,x*w,y*h,r,a);
    // ResizeObserver runs before paint. Redraw the resized backing store now.
    if(frame)cancelAnimationFrame(frame);
    dirty=true;
    render(performance.now());
  }
  function schedule() {
    if(!frame && !document.hidden)frame=requestAnimationFrame(render);
  }
  function invalidate() {
    dirty=true;
    schedule();
  }
  function render(now) {
    frame=0;
    if(document.hidden || !w || !h)return;
    const delta=last===null ? 0 : now-last;
    if(!dirty && delta<32){schedule();return;}
    last=now;
    if(!paused) time+=min(delta,70)/1000;
    network(time);
    if(visible || dirty) {
      if(!paused && !drag)pose+=min(delta,70)/1000;
      stars.style.transform=`rotate(${sin(time*.18)*9}deg)`;
      if(gpu) gpu(pose,w,h,dpr);
      else {
        if(dirty)poster(cv,w,h,dpr);
        cv.style.transform=`rotate(${sin(pose*.32)*6}deg) translateY(${sin(pose*.46)*1.4}%)`;
      }
    }
    dirty=false;
    if(!paused)schedule();
  }
  function pause(value) {
    paused=value;last=null;
    control.classList.toggle('paused',paused);
    const label=paused?'Play animation':'Pause animation';
    control.setAttribute('aria-label',label);
    control.title=label;
    invalidate();
  }
  cv.addEventListener("pointerdown",e=>{
    drag={x:e.clientX,y:e.clientY,yaw,tilt};
    cv.setPointerCapture(e.pointerId);
  });
  cv.addEventListener("pointermove",e=>{
    if(!drag)return;
    yaw=drag.yaw+(e.clientX-drag.x)*.007;
    tilt=drag.tilt+(drag.y-e.clientY)*.007;
    invalidate();
  });
  cv.addEventListener("lostpointercapture",()=>{drag=null;});
  cv.addEventListener("dblclick",()=>{yaw=-.33;tilt=.23;pose=0;invalidate();});
  cv.addEventListener('webglcontextlost',e=>e.preventDefault());
  cv.addEventListener('webglcontextrestored',()=>{gpu=gpuRenderer(cv);invalidate();});
  document.addEventListener('visibilitychange',()=>{
    last=null;
    if(document.hidden){cancelAnimationFrame(frame);frame=0;}
    else invalidate();
  });
  control.addEventListener('click',()=>pause(!paused));
  reduced.addEventListener('change',()=>pause(reduced.matches));
  new IntersectionObserver(([entry])=>{visible=entry.isIntersecting;invalidate();}).observe(cv);
  const observer=new ResizeObserver(resize);
  observer.observe(cv);
  observer.observe(field);
  control.hidden=false;
  pause(paused);
  resize();
})();
