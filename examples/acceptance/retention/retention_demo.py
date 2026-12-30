"""被测系统：备份清理。

RETENTION_DEMO_BUGGY=1 注入缺陷：只看到期就删，被钉住的和校验失败的也删。
唯一的例子（到期、没钉住、没失败）发现不了它，报告必须把失败归属到
Reclaim/kept 与 Reclaim/failed_kept。
"""

import os


class Backup:
    def __init__(self, expired: bool, pinned: bool, failed: bool, deleted: bool):
        self.expired = expired
        self.pinned = pinned
        self.failed = failed
        self.deleted = deleted


def reclaim(b: Backup) -> None:
    if os.environ.get("RETENTION_DEMO_BUGGY") == "1":
        b.deleted = b.expired
        return
    b.deleted = b.expired and not b.pinned and not b.failed
