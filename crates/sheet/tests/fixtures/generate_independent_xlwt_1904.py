#!/usr/bin/env python3
from pathlib import Path
import sys

import xlwt

output = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("independent-xlwt-1904.xls")
book = xlwt.Workbook()
book.dates_1904 = True
date = xlwt.easyxf(num_format_str="yyyy-mm-dd")
datetime = xlwt.easyxf(num_format_str="yyyy-mm-dd h:mm")
clock = xlwt.easyxf(num_format_str="h:mm")
duration = xlwt.easyxf(num_format_str="[h]:mm")
for name in ("Sheet1", "Sheet2"):
    sheet = book.add_sheet(name)
    sheet.write(1, 0, 0, date)
    sheet.write(2, 0, 1, date)
    sheet.write(3, 0, 43844, date)
    sheet.write(3, 1, 43844.5, datetime)
    sheet.write(3, 2, 0.5, clock)
    sheet.write(3, 3, 1.5, duration)
    sheet.write(3, 4, 43844, xlwt.easyxf(num_format_str="0"))
book.save(str(output))
