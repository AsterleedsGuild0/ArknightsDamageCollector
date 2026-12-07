import type { Messages } from './en';

const zhCN: Messages = {
  app: {
    title: '明日方舟伤害',
    subtitle: '卫戍协议',
    language: '语言',
  },
  language: {
    system: '跟随系统',
  },
  pages: {
    control: '覆盖层',
    settings: '设置',
  },
  status: {
    running: '运行中',
    stopped: '已停止',
    exited: '已退出',
    exitedWithCode: '已退出（{code}）',
  },
  control: {
    title: '伤害覆盖层',
    subtitle: '状态：{status}',
    description:
      '按已保存的设置启动覆盖层。覆盖层会运行采集器，并在游戏窗口上显示每名干员的伤害；停止覆盖层时，采集器也会一同停止。',
    unsaved: '设置有未保存的更改；覆盖层使用的是已保存的设置。',
    exited: '覆盖层已退出：{message}',
    start: '启动',
    stop: '停止',
  },
  settings: {
    overlayTab: '覆盖层',
    captureTab: '记录',
    scale: '面板缩放',
    scaleHint: '在按游戏窗口高度算出的尺寸上再乘以此倍数',
    horizontal: '水平位置',
    vertical: '垂直位置',
    positionHint: '面板左上角在游戏窗口中的相对位置',
    captureDir: '记录目录',
    captureDirPlaceholder: '采集器默认目录',
    captureDirHint:
      '填写绝对路径；留空则使用采集器默认目录。在 Proton 下，Linux 路径会以 Z: 路径传给采集器。',
    allowUac: 'Windows 拒绝读取时，允许弹出一次 UAC 提示',
    revert: '还原',
    save: '保存',
    saved: '设置已保存',
  },
  errors: {
    configDir: '无法定位配置目录：{detail}',
    readSettings: '无法读取 {path}：{detail}',
    writeSettings: '无法写入 {path}：{detail}',
    scaleRange: '缩放必须在 0.25 到 4 之间。',
    anchorRange: '面板位置必须在 0 到 1 之间。',
    relativeCaptureDir: '记录目录必须是绝对路径。',
    alreadyRunning: '覆盖层已在运行。',
    overlayMissing: '无法启动覆盖层：找不到 {path}。',
    gameNotRunning: '无法启动覆盖层：Arknights.exe 未运行，请先启动游戏。',
    multipleGames: '无法启动覆盖层：有多个游戏客户端在运行。',
    gameEnvironment: '无法启动覆盖层：游戏进程缺少 {variable}。',
    startOverlay: '无法启动覆盖层：{detail}',
    stopOverlay: '无法停止覆盖层：{detail}',
    stopTimedOut: '覆盖层或采集器没有退出。',
    overlayStatus: '无法读取覆盖层状态：{detail}',
  },
};

export default zhCN;
