pub const MAIN_CSS: &str = r#"
:root{--bg:#150826;--card:#251040;--card2:#2f1650;--line:#4a2470;--ink:#fdf4ff;--muted:#cdb2e8;--pink:#ff5fa2;--pink2:#ffb3d1;--lav:#b78cff;--gold:#ffd166;--mint:#7dffcb;--red:#ff7a7a}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent}
html,body{margin:0;padding:0;background:transparent;color:var(--ink);font-family:system-ui,-apple-system,"Segoe UI",Roboto,sans-serif;line-height:1.5;overscroll-behavior:none}
#app-root{background:radial-gradient(900px 500px at 50% -80px,#3a1470 0%,var(--bg) 55%);min-height:100vh;display:flex;flex-direction:column}
.screen{flex:1;display:flex;flex-direction:column;padding:14px 14px 10px;max-width:560px;width:100%;margin:0 auto}
.scroll{flex:1;overflow-y:auto}
.bar{display:flex;justify-content:space-between;align-items:center;font-size:13px;color:var(--muted);padding:2px 4px 10px}
.bar b{color:var(--ink);font-size:16px}
.online{color:var(--mint);font-size:12px}.offline{color:var(--red);font-size:12px}
.tabs{display:flex;gap:4px;border-top:1px solid var(--line);margin-top:10px;padding-top:8px;background:rgba(21,8,38,.92)}
.tabs button{flex:1;background:none;border:none;color:var(--muted);font-size:11px;cursor:pointer;padding:6px 0;border-radius:10px;position:relative}
.tabs button.act{color:var(--pink);font-weight:700;background:var(--card)}
.tabs .ic{display:block;font-size:17px}
.tabs .bdg{position:absolute;top:2px;right:calc(50% - 18px);background:var(--pink);color:#2a0a2e;font-size:10px;font-weight:800;border-radius:99px;padding:0 5px}
.logo{text-align:center;font-size:32px;font-weight:800;margin:22px 0 2px}
.logo .pink{color:var(--pink)}
.logo small{display:block;font-size:13px;color:var(--muted);font-weight:400;margin-top:2px}
.dots{display:flex;gap:10px;justify-content:center;margin:20px 0 8px;min-height:16px}
.dots i{width:14px;height:14px;border-radius:50%;border:2px solid var(--lav);display:block;transition:.15s}
.dots i.on{background:var(--pink);border-color:var(--pink);transform:scale(1.15)}
.shake{animation:shk .3s}
@keyframes shk{0%,100%{transform:translateX(0)}25%{transform:translateX(-7px)}75%{transform:translateX(7px)}}
.pad{display:grid;grid-template-columns:repeat(3,1fr);gap:10px;margin-top:14px}
.pad button{background:var(--card);border:1px solid var(--line);border-radius:14px;text-align:center;padding:14px 0;font-size:19px;color:var(--ink);cursor:pointer}
.pad button:active{background:var(--pink);color:#2a0a2e}
.pad button:disabled{opacity:.45}
.link{text-align:center;color:var(--lav);font-size:13px;margin-top:14px;cursor:pointer;background:none;border:none;width:100%}
.pinmsg{text-align:center;font-size:13px;min-height:20px;color:var(--pink2)}
.pinmsg.err{color:var(--red)}
.who{display:flex;gap:12px;align-items:center;background:var(--card);border:1px solid var(--line);border-radius:16px;padding:12px}
.ava{width:46px;height:46px;border-radius:50%;background:linear-gradient(140deg,var(--pink),var(--lav));display:flex;align-items:center;justify-content:center;font-weight:800;font-size:18px;color:#2a0a2e;flex:none;overflow:hidden}
.ava img{width:100%;height:100%;object-fit:cover}
.ava.b{background:linear-gradient(140deg,var(--gold),var(--pink2))}
.ava.big{width:84px;height:84px;font-size:32px}
.nm{font-weight:700}.st{font-size:12px;color:var(--muted)}
.bigbtn{background:var(--pink);color:#2a0a2e;font-weight:800;text-align:center;border-radius:14px;padding:14px;font-size:16px;margin-top:14px;cursor:pointer;border:none;width:100%}
.bigbtn:disabled{opacity:.5}
.ghostbtn{background:var(--card2);border:1px solid var(--line);text-align:center;border-radius:14px;padding:12px;font-size:14px;margin-top:10px;cursor:pointer;color:var(--ink);width:100%}
.ghostbtn.danger{color:var(--red)}
.cont{margin-top:14px;background:var(--card);border:1px solid var(--line);border-radius:16px;padding:12px}
.cont h3{margin:0 0 6px;font-size:12px;letter-spacing:1px;text-transform:uppercase;color:var(--gold)}
.prog{height:6px;background:#4a2470;border-radius:99px;margin-top:8px}
.prog i{display:block;height:100%;background:var(--pink);border-radius:99px;transition:width .3s}
.field{margin-top:12px}
.field label{display:block;font-size:12px;color:var(--muted);margin-bottom:5px}
.search{width:100%;background:var(--card);border:1px solid var(--line);border-radius:12px;padding:11px 12px;color:var(--ink);font-size:15px}
.search:focus{outline:2px solid var(--pink)}
.errbox{background:#2a0f45;border:1px solid var(--red);color:var(--red);border-radius:12px;padding:10px 12px;font-size:13px;margin-top:12px;text-align:center}
.okbox{background:#2a0f45;border:1px solid var(--mint);color:var(--mint);border-radius:12px;padding:10px 12px;font-size:13px;margin-top:12px;text-align:center}
.banner{background:#2a0f45;border:1px solid var(--gold);color:var(--gold);border-radius:12px;padding:10px 12px;font-size:13px;margin-top:12px;text-align:center}
.words{display:flex;gap:8px;flex-wrap:wrap;justify-content:center;margin-top:14px}
.words span{background:var(--card2);border:1px solid var(--pink);color:var(--pink2);border-radius:99px;padding:6px 14px;font-size:15px;font-weight:700}
.codebig{display:flex;gap:8px;justify-content:center;margin:16px 0 6px}
.codebig div{width:44px;height:54px;background:var(--card);border:1px solid var(--lav);border-radius:12px;display:flex;align-items:center;justify-content:center;font-size:22px;font-weight:800}
.video-wrap{position:relative;border:1px solid var(--line);border-radius:16px;overflow:hidden;background:transparent;aspect-ratio:16/9;width:100%}
.video-wrap.fs{position:fixed;inset:0;z-index:40;border:none;border-radius:0;aspect-ratio:auto;background:transparent}
.video-ph{position:absolute;inset:0;background:linear-gradient(145deg,#431a75,#180a2c 70%);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;padding:12px;text-align:center}
.yt-box{position:absolute;inset:0;background:#000}
.yt-box iframe{width:100%;height:100%;border:0}
.ovl{position:absolute;inset:0;display:flex;flex-direction:column;justify-content:space-between;padding:10px;z-index:5}
.ovl-top{display:flex;justify-content:space-between;align-items:flex-start;gap:8px}
.ovl-title{font-size:13px;color:var(--pink2);background:rgba(13,5,24,.72);border-radius:10px;padding:5px 9px;max-width:62%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.chipbtn{background:rgba(42,15,69,.92);border:1px solid var(--line);color:var(--ink);border-radius:99px;padding:6px 11px;font-size:12px;cursor:pointer}
.chipbtn.main{background:var(--pink);color:#2a0a2e;font-weight:800;border-color:var(--pink)}
.ovl-mid{display:flex;align-items:center;justify-content:center;gap:18px}
.play{width:60px;height:60px;border-radius:50%;background:var(--pink);color:#2a0a2e;display:flex;align-items:center;justify-content:center;font-size:23px;cursor:pointer;border:none}
.seekbtn{width:46px;height:46px;border-radius:50%;background:rgba(42,15,69,.9);border:1px solid var(--lav);color:var(--pink2);font-size:12px;font-weight:800;cursor:pointer}
.ovl-bot{background:rgba(13,5,24,.78);border-radius:12px;padding:8px 10px}
.vprog{height:8px;background:#4a2470;border-radius:99px;cursor:pointer;position:relative}
.vprog i{display:block;height:100%;background:var(--gold);border-radius:99px}
.vrow{display:flex;justify-content:space-between;align-items:center;margin-top:7px;gap:6px}
.vtime{font-size:11px;color:var(--muted)}
.vbtns{display:flex;gap:5px}
.vbtns button{background:var(--card2);border:1px solid var(--line);color:var(--ink);border-radius:9px;padding:5px 8px;font-size:12px;cursor:pointer}
.vbtns button.on{background:var(--pink);color:#2a0a2e;font-weight:800}
.catch{position:absolute;top:10px;left:10px;background:#2a0f45;border:1px solid var(--gold);color:var(--gold);font-size:11px;border-radius:99px;padding:4px 10px;z-index:6}
.pausedby{position:absolute;top:10px;right:10px;background:#2a0f45;border:1px solid var(--lav);color:var(--pink2);font-size:11px;border-radius:99px;padding:4px 10px;z-index:6}
.tapzones{position:absolute;inset:0;display:flex;z-index:4}
.tapzones div{flex:1}
.floaty{position:absolute;bottom:44px;font-size:25px;animation:rise 2.2s ease-out forwards;pointer-events:none;z-index:7}
@keyframes rise{from{transform:translateY(0);opacity:1}to{transform:translateY(-140px);opacity:0}}
.danmaku{position:absolute;left:0;right:0;top:8%;height:52%;overflow:hidden;pointer-events:none;z-index:6}
.dm{position:absolute;white-space:nowrap;font-size:15px;font-weight:700;text-shadow:0 1px 4px #000;color:#fff;transform:translateX(105%)}
.dm.partner{color:var(--pink2)}
.row{display:flex;gap:8px;margin-top:12px}
.btn{flex:1;text-align:center;border-radius:12px;padding:10px 4px;font-size:13px;border:1px solid var(--line);background:var(--card2);color:var(--ink);cursor:pointer}
.btn.main{background:var(--pink);border-color:var(--pink);color:#2a0a2e;font-weight:700}
.btn.danger{color:var(--red)}
.btn:disabled{opacity:.5}
.queue{margin-top:14px;background:var(--card);border:1px solid var(--line);border-radius:16px;padding:12px}
.queue h3{margin:0 0 8px;font-size:12px;letter-spacing:1px;text-transform:uppercase;color:var(--gold)}
.qitem{display:flex;align-items:center;gap:10px;padding:9px 0;border-top:1px solid var(--line);font-size:14px}
.qitem:first-of-type{border-top:none}
.qmain{flex:1;min-width:0}
.qtitle{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.who2{color:var(--muted);font-size:12px}
.x{color:var(--red);border:1px solid var(--line);border-radius:8px;padding:3px 9px;font-size:12px;background:none;cursor:pointer}
.mini{border:1px solid var(--line);border-radius:8px;padding:3px 7px;font-size:12px;background:var(--card2);color:var(--ink);cursor:pointer}
.react{display:flex;gap:8px;margin-top:12px}
.react button{flex:1;background:var(--card);border:1px solid var(--line);border-radius:12px;padding:9px 0;font-size:18px;cursor:pointer}
.react button:active{transform:scale(1.15)}
.res{display:flex;gap:10px;align-items:center;padding:10px 0;border-top:1px solid var(--line);font-size:14px}
.res:first-of-type{border-top:none}
.thumb{width:64px;height:40px;border-radius:8px;background:linear-gradient(140deg,#5b21a8,#2a0f45);flex:none;display:flex;align-items:center;justify-content:center;color:var(--pink2);overflow:hidden;font-size:15px}
.thumb img{width:100%;height:100%;object-fit:cover}
.dur{color:var(--muted);font-size:12px}
.badge{font-size:10px;border:1px solid var(--lav);color:var(--lav);border-radius:6px;padding:1px 5px;margin-left:6px}
.badge.gold{border-color:var(--gold);color:var(--gold)}
.badge.red{border-color:var(--red);color:var(--red)}
.badge.mint{border-color:var(--mint);color:var(--mint)}
.luck{background:#2a0f45;border:1px solid var(--gold);border-radius:14px;padding:14px;text-align:center;margin-top:14px}
.luck b{color:var(--gold);font-size:16px}
.luck p{margin:4px 0 0;color:var(--muted);font-size:13px}
.chat{display:flex;flex-direction:column;gap:10px;margin-top:10px;overflow-y:auto;padding-right:2px}
.bub{max-width:78%;padding:9px 12px;border-radius:16px;font-size:14px;word-break:break-word}
.bub.them{background:var(--card);border:1px solid var(--line);border-bottom-left-radius:4px;align-self:flex-start}
.bub.me{background:var(--pink);color:#2a0a2e;border-bottom-right-radius:4px;align-self:flex-end}
.vn{display:flex;align-items:center;gap:8px;cursor:pointer;background:none;border:none;color:inherit;font-size:14px;padding:0}
.wave{display:flex;gap:2px;align-items:center}
.wave i{width:3px;background:currentColor;border-radius:2px;display:block}
.inputbar{display:flex;gap:8px;margin-top:12px;align-items:center}
.inputbar input{flex:1;background:var(--card);border:1px solid var(--line);border-radius:99px;padding:10px 14px;color:var(--ink);font-size:14px}
.sendbtn{background:var(--pink);color:#2a0a2e;border:none;border-radius:50%;width:42px;height:42px;font-size:16px;font-weight:800;cursor:pointer;flex:none}
.micbtn{background:var(--card2);border:1px solid var(--line);color:var(--ink);border-radius:50%;width:42px;height:42px;font-size:16px;cursor:pointer;flex:none}
.micbtn.rec{background:var(--red);color:#2a0a2e}
.sheet{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:12px;margin-top:12px}
.sheet h3{margin:0 0 10px;font-size:12px;letter-spacing:1px;text-transform:uppercase;color:var(--gold)}
.srow{display:flex;justify-content:space-between;align-items:center;gap:10px;padding:8px 0;border-top:1px solid var(--line);font-size:14px}
.srow:first-of-type{border-top:none}
.chips{display:flex;gap:6px;flex-wrap:wrap}
.chips button{background:var(--card2);border:1px solid var(--line);color:var(--ink);border-radius:99px;padding:5px 10px;font-size:12px;cursor:pointer}
.chips button.on{background:var(--pink);color:#2a0a2e;font-weight:800;border-color:var(--pink)}
input[type=range]{accent-color:var(--pink);flex:1}
.switch{width:50px;height:28px;border-radius:99px;background:var(--card2);border:1px solid var(--line);position:relative;cursor:pointer;flex:none}
.switch i{position:absolute;top:2px;left:2px;width:22px;height:22px;border-radius:50%;background:var(--muted);transition:.2s;display:block}
.switch.on{background:var(--pink);border-color:var(--pink)}
.switch.on i{left:24px;background:#2a0a2e}
.dialog{background:var(--card);border:1px solid var(--pink);border-radius:16px;padding:14px;margin-top:12px;text-align:center}
.toast{position:fixed;left:50%;transform:translateX(-50%);bottom:84px;background:#2a0f45;border:1px solid var(--pink);color:var(--ink);border-radius:99px;padding:9px 16px;font-size:13px;z-index:60;max-width:88vw;text-align:center;box-shadow:0 8px 24px rgba(0,0,0,.5)}
.fschat{position:fixed;inset:0;z-index:50;background:rgba(13,5,24,.94);display:flex;flex-direction:column;padding:14px}
.lockbtn{position:absolute;right:12px;bottom:86px;z-index:8;background:rgba(42,15,69,.92);border:1px solid var(--gold);color:var(--gold);border-radius:99px;padding:7px 12px;font-size:12px;cursor:pointer}
.empty{text-align:center;color:var(--muted);font-size:13px;padding:18px 8px}
.seg{display:flex;gap:6px;margin-top:12px}
.seg button{flex:1;background:var(--card2);border:1px solid var(--line);color:var(--ink);border-radius:12px;padding:9px 0;font-size:13px;cursor:pointer}
.seg button.on{background:var(--pink);color:#2a0a2e;font-weight:800;border-color:var(--pink)}
"#;
