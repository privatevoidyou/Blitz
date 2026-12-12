import { useEffect, useState } from 'react';
import { useStore } from '../state/store';
import { fmtBytes } from '../types';
import { Icon } from './Icons';
import { LiquidButton } from './LiquidKit';

/** 仅在勾选大文件 / 重复文件 / AI 推荐 / 谨慎项 / 自定义规则时弹出的一次性确认窗；点击开始清理后立即关闭并在主界面原地执行 */
export function ConfirmSheet() {
  const { sheet, plan, cleaning, isElevated, error, setSheet, startClean } = useStore();
  const [ack, setAck] = useState(false);

  useEffect(() => {
    if (sheet) setAck(false);
  }, [sheet, plan?.planId]);

  useEffect(() => {
    if (!sheet || cleaning) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setSheet(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [sheet, cleaning, setSheet]);

  if (!sheet || !plan || cleaning) return null;

  const permanent = plan.deleteMode === 'permanent';
  const needUac = plan.needsAdmin && !isElevated;
  const bigCount = plan.bigCount;
  const dupCount = plan.dupCount;
  const needAck = plan.requiresAck || bigCount > 0 || dupCount > 0;

  return (
    <div className="sheet on" onClick={() => setSheet(false)}>
      <div
        className="panel popover-surface"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="panel-head">
          <h3>即将清理 {fmtBytes(plan.bytes)}</h3>
          <div className="sub">
            共 {plan.files.toLocaleString()} 个文件 · {permanent ? '彻底删除并立即释放空间' : '移入回收站'}
          </div>
        </div>

        <div className="panel-body">
          <div className="summary">
            <div>
              <span>预计释放</span>
              <b>{fmtBytes(plan.bytes)}</b>
            </div>
            <div>
              <span>涉及文件</span>
              <b>{plan.files.toLocaleString()} 个</b>
            </div>
            <div>
              <span>执行权限</span>
              <b>{isElevated ? '管理员权限' : needUac ? '需授权一次' : '当前权限'}</b>
            </div>
          </div>

          <ul className="sheet-list">
            {permanent ? (
              <li className="warn">
                <Icon name="warn" />
                <span>
                  清理后将<b>立即释放磁盘空间</b>，删除的文件无法从回收站还原。
                </span>
              </li>
            ) : (
              <li>
                <Icon name="check" />
                <span>
                  文件将<b>移入系统回收站</b>，可在清空前自行还原。
                </span>
              </li>
            )}
            {needUac ? (
              <li className="warn">
                <Icon name="shield" />
                <span>本次包含系统缓存目录，点击后请在系统授权弹窗中点「是」；取消不会删除任何文件。</span>
              </li>
            ) : null}
            <li>
              <Icon name="check" />
              <span>正在被软件使用的文件会自动跳过，绝不强行关闭软件。</span>
            </li>
            {plan.blocked.length > 0 ? (
              <li className="warn">
                <Icon name="shield" />
                <span>
                  已有 <b>{plan.blocked.length}</b> 项被安全策略拦截跳过：{plan.blocked[0][1]}
                  {plan.blocked.length > 1 ? ` 等 ${plan.blocked.length} 项` : ''}
                </span>
              </li>
            ) : null}
            {plan.unsupported.length > 0 ? (
              <li>
                <Icon name="info" />
                <span>另有 {plan.unsupported.length} 项仅作展示，本次不会改动。</span>
              </li>
            ) : null}
          </ul>

          {needAck ? (
            <button type="button" className={`ack ${ack ? 'on' : ''}`} onClick={() => setAck((v) => !v)}>
              <span className="ack-box">
                <Icon name="check" />
              </span>
              <span>
                {bigCount > 0 && dupCount > 0 ? (
                  <>
                    我确认删除 <b>{bigCount}</b> 个大文件与 <b>{dupCount}</b> 个重复副本，已核对用途并保留原件。
                  </>
                ) : bigCount > 0 ? (
                  <>
                    我确认删除 <b>{bigCount}</b> 个超过 500 MB 的个人大文件，已核对用途。
                  </>
                ) : dupCount > 0 ? (
                  <>
                    我确认删除 <b>{dupCount}</b> 个选中的重复副本文件，每组均已保留原件。
                  </>
                ) : (
                  <>我已核对所选清理项目与路径，确认继续执行。</>
                )}
              </span>
            </button>
          ) : null}

          {error ? <div className="errbar">{error}</div> : null}
        </div>

        <div className="row2">
          <LiquidButton variant="glass" onClick={() => setSheet(false)}>
            取消
          </LiquidButton>
          <LiquidButton
            variant={permanent ? 'danger' : 'primary'}
            sheen={plan.files > 0 && !!plan.planId && (!needAck || ack)}
            onClick={() => startClean(ack)}
            disabled={plan.files === 0 || !plan.planId || (needAck && !ack)}
          >
            {permanent ? '开始清理' : '移入回收站'}
          </LiquidButton>
        </div>
      </div>
    </div>
  );
}
