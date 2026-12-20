// Orthographic projection of a tubular trefoil with a depth-sorted wire mesh.
(() => {
  const cv = document.getElementById("knot");
  const ctx = cv.getContext("2d");
  if (!ctx) return;
  const {sin,cos,PI,hypot,min,max,pow} = Math;
  const tau = 2*PI, slices = 234, sides = 44;
  const plus = (a,b) => a.map((x,i)=>x+b[i]);
  const mul = (a,d) => a.map(x=>x*d);
  const unit = a => mul(a,1/hypot(...a));
  const cross = ([a,b,c],[d,e,f]) => [b*f-c*e,c*d-a*f,a*e-b*d];
  const curve = t => [(2.12+1.16*cos(3*t))*cos(2*t),(2.12+1.16*cos(3*t))*sin(2*t),1.12*sin(3*t)];
  const points = [];
  for (let i=0; i<slices; i++) {
    const t = i*tau/slices;
    const p = curve(t);
    const tangent = unit(plus(curve(t+.0001),mul(curve(t-.0001),-1)));
    const side = unit(cross(tangent,[0,0,1]));
    const up = cross(tangent,side);
    for (let j=0; j<sides; j++) {
      const v = j*tau/sides;
      const n = plus(mul(side,cos(v)),mul(up,sin(v)));
      points.push({p:plus(p,mul(n,.61)), n, i,j});
    }
  }
  let yaw = -.33, tilt = .23, spin = -.82;
  const turn = ([x,y,z]) => {
    let X = x*cos(spin) - y*sin(spin), Y = x*sin(spin)+y*cos(spin);
    let ax = X*cos(yaw) + z*sin(yaw), az = z*cos(yaw) - X*sin(yaw);
    return [ax,Y*cos(tilt)-az*sin(tilt),Y*sin(tilt)+az*cos(tilt)];
  };
  const mix = (a,b,t) => 'rgb('+a.map((x,i)=>Math.round(x+(b[i]-x)*t)).join(',')+')';
  function draw() {
    const w = cv.clientWidth, h=cv.clientHeight, res = min(2.4,max(1.65,devicePixelRatio));
    if (!w || !h) return;
    cv.width = w*res; cv.height=h*res;
    ctx.setTransform(res,0,0,res,0,0);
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
    // Reproducible stars radiate from the graph even on an offline page.
    let state=407;
    const rand=()=>((state=state*16807%2147483647)/2147483647);
    function dot(x,y,size,alpha) {
      const glow=ctx.createRadialGradient(x,y,0,x,y,size*6);
      glow.addColorStop(0,'rgba(119,255,218,'+alpha*.65+')');
      glow.addColorStop(1,'rgba(45,255,205,0)');
      ctx.fillStyle=glow;ctx.fillRect(x-6*size,y-6*size,12*size,12*size);
      ctx.fillStyle='rgba(206,255,240,'+alpha+')';
      ctx.beginPath();ctx.arc(x,y,size,0,tau);ctx.fill();
    }
    for(let i=0;i<525;i++){
      const a=rand()*tau,d=rand()**.54;
      const x=w*(.5+.485*d*cos(a)),y=h*(.5+.475*d*sin(a));
      dot(x,y,.33+rand()**4*1.05,rand()*.85);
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
      if(!hidden)dot(p.x,p.y,sw*(.9+depth*1.3),.95);
    }
  }
  let drag, frame;
  const redraw=()=>{cancelAnimationFrame(frame);frame=requestAnimationFrame(draw);};
  cv.addEventListener("pointerdown",e=>{
    drag={x:e.clientX,y:e.clientY,yaw,tilt};
    cv.setPointerCapture(e.pointerId);
  });
  cv.addEventListener("pointermove",e=>{
    if(!drag)return;
    yaw=drag.yaw+(e.clientX-drag.x)*.007;tilt=drag.tilt+(drag.y-e.clientY)*.007;
    redraw();
  });
  cv.addEventListener("lostpointercapture",()=>drag=null);
  cv.addEventListener("dblclick",()=>{yaw=-.33;tilt=.23;redraw()});
  new ResizeObserver(redraw).observe(cv);
  draw();
})();
