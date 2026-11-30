# DAL OBC documentation

Operate DALTUI, inspect the flight software, and look up **ICD v1.2** frames
from one place. The left menu groups documents by task; nested groups expand
independently. Expand the current page in the left menu to find its main sections.

## Choose a task

| Task | Open |
| --- | --- |
| Install or restart OBC services | [Deployment and services](deployment.md) |
| Open DALTUI on OBC, Linux or Raspberry Pi | [Run DALTUI](daltui-running.md) |
| Run the Windows client | [Windows terminal](daltui-windows.md) |
| Download OBC files with their original names and folders | [File collection](obc-file-collection.md) |
| Diagnose missing data or command failures | [Logs and troubleshooting](flight-software-logs.md) |
| Monitor or configure EXP flow sensors | [Flow sensors](exp-flow-sensors.md) |
| Find a console command | [Flight command register](flight-command-register.md) |
| Find a native TC/TM frame | [ICD v1.2 command tables](icd1.2.md#tmtc-summary) |
| Check implementation limits and remaining work | [Communication checklist](icd-v1p2-communication-checklist.md) |

## How the documentation is organized

- **Operations**: installation, DALTUI clients, file collection and logs.
- **Flight software**: architecture, interfaces, command tools and verification.
- **ICD v1.2**: source frame tables, payload definitions, console mapping,
  supplementary DAL extensions and the dated compliance checklist.
- **Hardware**: MPU/FPGA references and the separate RS-422 service review.

Native PDF commands and DAL extensions are identified separately. An accepted
command does not prove that the hardware completed it; inspect status, validity
and completion results as described by the relevant guide.

## Build or preview this site

Run from `service/dal_obc_fsw`:

```sh
python3 -m pip install -r requirements-docs.txt
mkdocs serve -f mkdocs.yml
```

For a checked static build:

```sh
mkdocs build --strict -f mkdocs.yml
```

The output is `build-mkdocs/`. The active source reference is the bundled
[BEE-DAL ICD v1.2 PDF](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf).
