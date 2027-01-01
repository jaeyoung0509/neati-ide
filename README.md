# neati-ide

Claude Code가 한 작업을 **Goal 단위로 기록하고, Winc 안에서 코드와 함께 단계별로 다시 보는** 프로토타입입니다.

`claude`는 수정하지 않은 공식 프로그램을 터미널에서 그대로 쓰고, 훅으로 과정을 기록합니다.

```
claude (터미널) ──훅──▶ neati-goal ──▶ ~/.neati-goal/goals.db ──▶ Winc 플러그인 (Goal 패널)
       ▲                                                              │
       └──────────────── /neati:fix ◀── 수정 요청 ──────────────────────┘
```

## 설치

필요한 것: Rust, Git, [Winc](https://github.com/DEEIX-AI/Winc) 0.4 이상, Claude Code.

```bash
git clone https://github.com/jaeyoung0509/neati-ide.git
cd neati-ide
./scripts/install.sh
```

Winc에서 **Settings → Plugins → Add Plugin**으로 `winc-plugin` 폴더를 추가하고 권한을 허용합니다.

## 쓰는 법

1. Winc 터미널에서 작업할 저장소로 이동해 실행합니다. 경로는 이 저장소를 받은 위치로 바꾸세요.

   ```bash
   claude --plugin-dir /path/to/neati-ide/claude-plugin
   ```

2. 평소처럼 작업을 시킵니다. 첫 요청(또는 `/goal …`)이 Goal이 됩니다.
3. 끝나면 `/neati:playback`을 입력합니다. Claude가 리뷰를 쓰고 Goal 패널에 나타납니다.
4. **다음**을 누르면 단계마다 해당 코드로 이동합니다. **판단할 것만**을 고르면 판단이 필요한 단계와 통과하지 않은 검증만 나옵니다.
5. 고칠 것이 있으면 그 단계에서 요청을 적습니다. 터미널의 Claude에 `/neati:fix`가 입력되고, Enter는 직접 누릅니다. 다음 리뷰에서는 바뀐 단계가 표시됩니다.
6. **Goal 승인**을 누르면 끝나고, 다음 요청부터 새 Goal이 됩니다.

## 알아둘 것

- 테스트 결과는 Claude의 말이 아니라 **기록된 실행 결과**로 표시합니다. 실행 후 파일이 바뀌었거나, 파이프 때문에 성공 여부를 알 수 없으면 그렇게 표시합니다.
- 프롬프트, 명령, 답변은 이 컴퓨터의 `~/.neati-goal/goals.db`에만 저장합니다. `NEATI_GOAL_DB`로 위치를 바꿀 수 있습니다.
- 작업 전후 상태를 보존하려고 저장소에 `refs/neati-goal/…` 참조를 만듭니다. 브랜치, 인덱스, 작업 파일은 건드리지 않습니다.

## 아직 안 되는 것

- 설치된 Winc 앱에서 전체 흐름을 직접 눌러보는 확인은 아직 하지 않았습니다. 화면과 코드 이동은 Winc 소스의 렌더러에 연결해 확인했습니다.
- Winc는 클릭 직후에만 파일을 열게 허용하므로 자동 재생은 안 됩니다. Diff 화면의 특정 줄로 이동하는 것도 안 됩니다.
- Codex는 아직 연결하지 않았습니다.

## 구조

- `crates/goal-core`: 저장소, 스냅샷, 훅 처리, 리뷰 검증. 화면과 무관합니다.
- `crates/neati-goal`: 명령과 Winc 플러그인을 담은 실행 파일.
- `winc-plugin`, `claude-plugin`: 각 프로그램에 등록하는 폴더.
