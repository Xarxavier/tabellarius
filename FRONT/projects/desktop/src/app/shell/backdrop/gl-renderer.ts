/**
 * WebGL part of the animated background: one fragment shader with two modes.
 *
 * - `horizon`: a black hole traced per pixel (rays bent around it in the Schwarzschild metric),
 *   its accretion disk with relativistic Doppler beaming, and a filmic tone map.
 * - `cosmos`: a procedural starfield with nebulae; the Constellation variant renders it once,
 *   still, and keeps only the resulting bitmap.
 *
 * Callers render at reduced resolution and release the context (`dispose`) when switching away.
 */

export type GlMode = 'horizon' | 'cosmos';

export interface GlFrame {
  /** Seconds. */
  readonly time: number;
  /** Intensity, 0–1. */
  readonly intensity: number;
  /** Pointer presence, 0–1. */
  readonly pointer: number;
  /** Pointer position as a fraction of the surface (0–1, y down). */
  readonly px: number;
  readonly py: number;
}

export interface GlRenderer {
  draw(mode: GlMode, frame: GlFrame): void;
  /** Frees the GPU context at once (`WEBGL_lose_context`). */
  dispose(): void;
}

const VERTEX = 'attribute vec2 p; void main(){ gl_Position = vec4(p, 0., 1.); }';

const FRAGMENT = `precision highp float;
uniform vec2 uRes; uniform float uTime, uK, uMa, uMode; uniform vec2 uM, uMp;
float h21(vec2 p){ p=fract(p*vec2(123.34,456.21)); p+=dot(p,p+45.32); return fract(p.x*p.y); }
float h31(vec3 p){ p=fract(p*vec3(.1031,.1030,.0973)); p+=dot(p,p.yzx+33.33); return fract((p.x+p.y)*p.z); }
float vn(vec2 p){ vec2 i=floor(p),f=fract(p); f=f*f*(3.-2.*f);
  return mix(mix(h21(i),h21(i+vec2(1,0)),f.x),mix(h21(i+vec2(0,1)),h21(i+1.),f.x),f.y); }
float fbm(vec2 p){ float s=0.,a=.5; for(int i=0;i<5;i++){ s+=a*vn(p); p=p*2.03+vec2(1.7,9.2); a*=.5; } return s; }
vec3 sky(vec3 d){
  vec3 c=vec3(0.);
  for(int l=0;l<4;l++){
    float sc = l==0 ? 70. : (l==1 ? 150. : (l==2 ? 300. : 560.));
    vec3 q=d*sc, id=floor(q), f=fract(q)-.5; float h=h31(id+float(l)*17.), th=l<2?.94:.86;
    if(h>th){ vec3 o=vec3(h31(id+1.),h31(id+2.),h31(id+3.))-.5; float dd=length(f-o*.5);
      float b=smoothstep(.18,0.,dd)*(.35+.65*(h-th)/(1.-th))*(.6+.4*sin(uTime*(1.+h*3.)+h*50.));
      vec3 tint=mix(vec3(.65,.78,1.),vec3(1.,.78,.55),h31(id+7.));
      c+=tint*b*(l==0?2.6:(l==1?1.4:(l==2?.9:.6))); }
  }
  float band=exp(-pow(d.y*2.6+.35*d.x,2.)*2.);
  c+=vec3(.32,.26,.38)*band*pow(fbm(d.xz*3.+d.y*2.),2.)*.6;
  return c;
}
vec3 nebula(vec3 d){
  vec2 q=d.xy/(d.z+1.6)*2.4+vec2(uTime*.003,0.);
  float n1=fbm(q*1.5+fbm(q*3.)*1.3), n2=fbm(q*2.2+7.+fbm(q*2.)*1.6), n3=fbm(q*1.1-4.);
  vec3 c=vec3(.10,.30,.62)*pow(n1,4.5)*2.6+vec3(.60,.16,.46)*pow(n2,5.)*3.+vec3(.85,.45,.2)*pow(n3,6.)*1.4;
  return c*(1.-.6*smoothstep(.55,.82,fbm(q*4.+3.)));
}
vec3 diskCol(float T){
  vec3 c=mix(vec3(1.,.16,.02),vec3(1.,.5,.15),smoothstep(0.,.45,T));
  c=mix(c,vec3(1.,.8,.55),smoothstep(.5,1.,T));
  return mix(c,vec3(.78,.86,1.),smoothstep(1.,1.6,T));
}
vec3 blackhole(vec2 uv){
  float yaw=uM.x*.22*uMa, pitch=.085+uM.y*.07*uMa;
  vec3 ro=vec3(0.,sin(pitch),-cos(pitch))*27.;
  float cy=cos(yaw), sy=sin(yaw); ro.xz=mat2(cy,-sy,sy,cy)*ro.xz;
  vec3 fw=normalize(-ro), rt=normalize(cross(vec3(0.,1.,0.),fw)), up=cross(fw,rt);
  vec3 v=normalize(fw*2.0+uv.x*rt+uv.y*up), p=ro, hv=cross(p,v);
  float h2=dot(hv,hv), tr=1., rmin=99.; vec3 col=vec3(0.), haze=vec3(0.); bool hole=false;
  for(int i=0;i<240;i++){
    float r2=dot(p,p), r=sqrt(r2);
    if(r<1.){ hole=true; break; }
    if(r>45. && dot(p,v)>0.) break;
    rmin=min(rmin,r);
    float dt=clamp(.05*r,.015,1.6);
    float rxz=length(p.xz);
    haze+=tr*vec3(1.,.6,.3)*exp(-abs(p.y)*2.2)*smoothstep(14.,3.,rxz)*smoothstep(1.8,2.8,rxz)*dt*.03;
    v+=-1.5*h2*p/(r2*r2*r)*dt;
    vec3 pn=p+v*dt;
    if(p.y*pn.y<0.){
      vec3 q=mix(p,pn,p.y/(p.y-pn.y)); float rq=length(q.xz);
      if(rq>2.3 && rq<12.){
        float x=(rq-2.3)/9.7, ang=uTime*1.1/pow(rq,1.5), ca=cos(ang), sa=sin(ang);
        vec2 rot=mat2(ca,-sa,sa,ca)*q.xz;
        float turb=fbm(rot*1.3), rings=.5+.5*sin(rq*5.+turb*5.);
        float dens=mix(.7,1.,rings)*mix(.75,1.15,fbm(rot*3.1+4.))*smoothstep(0.,.05,x)*smoothstep(1.,.55,x);
        vec3 u=normalize(vec3(-q.z,0.,q.x)); float b=min(.45,sqrt(.5/(rq-1.))*.8);
        float D=sqrt(1.-b*b)/(1.-b*dot(u,-normalize(v)));
        float T=pow(2.3/rq,.7)*.95*D*sqrt(1.-1./rq)*1.2;
        vec3 em=diskCol(min(T,1.))*pow(T,1.4)*clamp(D*D*D,.08,4.)*dens*3.;
        float a=clamp(dens*.95,0.,.96);
        col+=tr*em*a; tr*=1.-a;
      }
    }
    p=pn;
    if(tr<.01) break;
  }
  if(!hole){ vec3 d=normalize(v); col+=tr*(sky(d)*1.2+nebula(d));
    col+=tr*vec3(1.,.82,.6)*exp(-max(rmin-1.5,0.)*4.5)*.9; }
  return col+haze;
}
vec3 cosmos(vec2 uv, vec2 mu){
  vec3 d=normalize(vec3(uv*1.25-uM*.03*uMa,1.));
  vec3 col=sky(d)*1.7+nebula(d)*.9;
  float md=length(uv-mu); col+=col*exp(-md*md/.03)*1.1*uMa;
  return col;
}
void main(){
  vec2 fc=gl_FragCoord.xy; vec3 col;
  vec2 sc=fc/uRes;
  if(uMode>.5){ vec2 uv=(fc-vec2(.6,.5)*uRes)/uRes.y; col=blackhole(uv);
    col+=vec3(1.,.72,.45)*.22*exp(-abs(uv.y)*70.)*exp(-abs(uv.x)*1.4);
    col=1.-exp(-col*1.7); }
  else { vec2 c0=vec2(.5)*uRes, uv=(fc-c0)/uRes.y, mu=(uMp*uRes-c0)/uRes.y; col=cosmos(uv,mu); col=1.-exp(-col*1.4); }
  col*=mix(.55,1.,smoothstep(1.15,.35,length(sc-.5)*1.6));
  col+=(h21(fc+fract(uTime*7.)*91.)-.5)*.018;
  col=pow(max(col,0.)*min(uK*1.2,1.2),vec3(.92));
  gl_FragColor=vec4(col,1.);
}`;

const UNIFORMS = ['uRes', 'uTime', 'uK', 'uMa', 'uMode', 'uM', 'uMp'] as const;

/**
 * Creates a renderer on `canvas`, or returns `null` when WebGL is unavailable, software-only or
 * the shader does not compile (the caller falls back to the Minimal background). `preserve` keeps
 * the drawn frame readable afterwards (for a one-off snapshot). Also used to rebuild the renderer
 * on the same canvas after `webglcontextrestored` (the restored context has no program left).
 */
export function createGlRenderer(
  canvas: HTMLCanvasElement,
  options: { readonly preserve?: boolean } = {},
): GlRenderer | null {
  let gl: WebGLRenderingContext | null = null;
  try {
    gl = canvas.getContext('webgl', {
      antialias: false,
      premultipliedAlpha: false,
      // Only a snapshot (read back with drawImage) needs the buffer kept after compositing.
      preserveDrawingBuffer: options.preserve ?? false,
      powerPreference: 'low-power',
      // Software-rendered WebGL (no usable GPU) would make the shader cost a CPU core: refuse it,
      // so the caller falls back to the Canvas 2D Minimal background.
      failIfMajorPerformanceCaveat: true,
    }) as WebGLRenderingContext | null;
  } catch {
    gl = null;
  }
  if (!gl) return null;
  const ctx = gl;
  const lose = () => ctx.getExtension('WEBGL_lose_context')?.loseContext();
  const shader = (type: number, source: string): WebGLShader => {
    const s = ctx.createShader(type);
    if (!s) throw new Error('shader');
    ctx.shaderSource(s, source);
    ctx.compileShader(s);
    if (!ctx.getShaderParameter(s, ctx.COMPILE_STATUS))
      throw new Error(ctx.getShaderInfoLog(s) ?? 'shader');
    return s;
  };
  try {
    const program = ctx.createProgram();
    if (!program) throw new Error('program');
    ctx.attachShader(program, shader(ctx.VERTEX_SHADER, VERTEX));
    ctx.attachShader(program, shader(ctx.FRAGMENT_SHADER, FRAGMENT));
    ctx.linkProgram(program);
    if (!ctx.getProgramParameter(program, ctx.LINK_STATUS)) throw new Error('link');
    ctx.useProgram(program);
    ctx.bindBuffer(ctx.ARRAY_BUFFER, ctx.createBuffer());
    ctx.bufferData(ctx.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), ctx.STATIC_DRAW);
    const loc = ctx.getAttribLocation(program, 'p');
    ctx.enableVertexAttribArray(loc);
    ctx.vertexAttribPointer(loc, 2, ctx.FLOAT, false, 0, 0);
    const u = Object.fromEntries(
      UNIFORMS.map((n) => [n, ctx.getUniformLocation(program, n)]),
    ) as Record<(typeof UNIFORMS)[number], WebGLUniformLocation | null>;
    let disposed = false;
    return {
      draw(mode, f) {
        if (disposed || ctx.isContextLost()) return;
        const w = ctx.drawingBufferWidth;
        const h = ctx.drawingBufferHeight;
        ctx.viewport(0, 0, w, h);
        ctx.uniform2f(u.uRes, w, h);
        ctx.uniform1f(u.uTime, f.time);
        ctx.uniform1f(u.uK, f.intensity);
        ctx.uniform1f(u.uMa, f.pointer);
        ctx.uniform1f(u.uMode, mode === 'horizon' ? 1 : 0);
        ctx.uniform2f(u.uM, f.px * 2 - 1, -(f.py * 2 - 1));
        ctx.uniform2f(u.uMp, f.px, 1 - f.py);
        ctx.drawArrays(ctx.TRIANGLES, 0, 3);
      },
      dispose() {
        if (disposed) return;
        disposed = true;
        lose();
      },
    };
  } catch {
    lose();
    return null;
  }
}
